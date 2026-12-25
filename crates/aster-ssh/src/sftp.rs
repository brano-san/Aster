use tokio_util::sync::CancellationToken;
use crate::sftp_publish::{EditBase, SaveError, SaveRisk};
use crossbeam_channel::Sender;
use aster_proto::download::Collision;
use russh_sftp::client::SftpSession;
use russh_sftp::client::{error::Error as SftpError, fs::File as SftpFile};
use russh_sftp::protocol::{OpenFlags, StatusCode};
use std::collections::HashMap;
use crate::sftp_writes::{Batch, Registry, Writing};
use std::future::Future;
use std::hash::{DefaultHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use crate::sftp_transfer::{CHUNK, Reporter, Transfer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const EDIT_POLL: Duration = if cfg!(test) { Duration::from_millis(60) } else { Duration::from_secs(1) };

pub use aster_proto::remote_file::{sort_by_name as sort, FileEntry as Entry};
pub use crate::sftp_reads::{ReadClient, ReadLease, ReadReply};

const READS_FILLING_THE_CHANNEL_WINDOW: usize = 8;
const REPLY_TIMEOUT_SECS: u64 = 120;

pub(crate) fn protocol() -> russh_sftp::client::Config {
    russh_sftp::client::Config { max_concurrent_reads: READS_FILLING_THE_CHANNEL_WINDOW, request_timeout_secs: REPLY_TIMEOUT_SECS, ..Default::default() }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    List { id: u64, paths: Vec<String> },
    OpenLink { id: u64, path: String },
    Download { id: u64, remote: String, dir: PathBuf, choice: Collision },
    View { remote: String, preview: bool, target: Option<u64> },
    Upload { id: u64, local: PathBuf, dir: String, choice: Collision },
    PasteImage { id: u64, local: PathBuf },
    Mkdir { path: String },
    Remove { path: String, dir: bool },
    Rename { from: String, to: String },
    Edit { id: u64, remote: String, dir: PathBuf },
    Chmod { path: String, mode: u32, recursive: bool },
    Cancel { id: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewError { RegularFile, Limit(u64), Remote(String) }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Listing { id: u64, path: String, entries: Vec<Entry> },
    LinkFile { id: u64, path: String },
    NavigationFailed { id: u64, error: String },
    Progress { id: u64, done: u64, total: u64 },
    Downloaded { id: u64, local: PathBuf },
    Collision { id: u64, local: PathBuf, replaceable: bool },
    UploadCollision { id: u64, remote: String, replaceable: bool },
    Viewed { remote: String, preview: bool, target: Option<u64>, result: Result<Vec<u8>, ViewError> },
    Uploaded { id: u64, remote: String },
    Changed { dir: String },
    Editing { id: u64, local: PathBuf },
    Saved { id: u64, remote: String, atomic: bool },
    SaveFailed { id: u64, error: String },
    Failed { id: Option<u64>, error: String },
}

pub(crate) struct Pending {
    items: std::collections::BTreeMap<u64, Request>,
    transfers: HashMap<u64, u64>,
    next: u64,
    bytes: usize,
    replies: Sender<Reply>,
}

impl Pending {
    pub(crate) fn new(replies: Sender<Reply>) -> Self {
        Self { items: Default::default(), transfers: HashMap::new(), next: 0, bytes: 0, replies }
    }

    pub(crate) fn push(&mut self, request: Request) {
        if let Request::Cancel { id } = request {
            if let Some(key) = self.transfers.remove(&id) {
                self.bytes -= self.items.remove(&key).unwrap().path_bytes();
                let _ = self.replies.send(request.failure("cancelled".into()));
            }
            return;
        }
        let bytes = request.path_bytes();
        if self.items.len() >= MAX_WAITING || bytes > MAX_PATH_BYTES - self.bytes {
            let _ = self.replies.send(request.failure("SFTP request queue limit exceeded".into()));
            return;
        }
        if let Some(id) = request.transfer_id() {
            if self.transfers.contains_key(&id) {
                let _ = self.replies.send(request.failure("duplicate transfer identifier".into()));
                return;
            }
            self.transfers.insert(id, self.next);
        }
        self.bytes += bytes;
        self.items.insert(self.next, request);
        self.next = self.next.wrapping_add(1);
    }

    fn drain(&mut self) -> std::collections::btree_map::IntoValues<u64, Request> {
        self.transfers = HashMap::new();
        self.next = 0;
        self.bytes = 0;
        std::mem::take(&mut self.items).into_values()
    }

    pub(crate) fn submit(&mut self, files: &Files) {
        for request in self.drain() { files.handle(request); }
    }

    pub(crate) fn fail(&mut self, error: &str) {
        for request in self.drain() { let _ = self.replies.send(request.failure(error.into())); }
    }
}

impl Drop for Pending {
    fn drop(&mut self) { self.fail("connection closed"); }
}

impl Request {
    fn transfer_id(&self) -> Option<u64> {
        match self {
            Self::Download { id, .. } | Self::Upload { id, .. } | Self::PasteImage { id, .. } | Self::Edit { id, .. } => Some(*id),
            _ => None,
        }
    }

    pub(crate) fn failure(&self, error: String) -> Reply {
        match self {
            Self::View { remote, preview, target } => Reply::Viewed { remote: remote.clone(), preview: *preview, target: *target, result: Err(ViewError::Remote(error)) },
            Self::List { id, .. } | Self::OpenLink { id, .. } => Reply::NavigationFailed { id: *id, error },
            Self::Download { id, .. } | Self::Upload { id, .. } | Self::PasteImage { id, .. } | Self::Edit { id, .. } | Self::Cancel { id } => Reply::Failed { id: Some(*id), error },
            _ => Reply::Failed { id: None, error },
        }
    }
}

pub use aster_proto::remote_path::{join, parent};

pub fn file_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

pub(super) fn remote_component(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\0'])
}

pub fn local_name(remote: &str) -> String {
    safe_name(file_name(remote), cfg!(windows))
}

pub(super) fn safe_name(name: &str, windows: bool) -> String {
    if !windows {
        return if remote_component(name) { name.to_owned() } else if matches!(name, "" | "." | "..") { "download".into() } else { name.replace(['/', '\0'], "_") };
    }
    let name: String = name.chars().map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c }).collect();
    let name = name.trim_end_matches(['.', ' ']).to_owned();
    if name.is_empty() {
        "download".into()
    } else if aster_proto::remote_path::device_name(&name) {
        format!("_{name}")
    } else {
        name
    }
}

pub(super) const NAME_ATTEMPTS: u64 = 4096;

pub fn unique(dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    reserve_name(dir, name, false, None)
}

pub(super) fn reserve_name(dir: &Path, name: &str, directory: bool, cancel: Option<&CancellationToken>) -> std::io::Result<PathBuf> {
    let safe = local_name(name);
    for index in 0..NAME_ATTEMPTS {
        if cancel.is_some_and(CancellationToken::is_cancelled) { return Err(std::io::ErrorKind::Interrupted.into()); }
        let candidate = dir.join(numbered_name(&safe, index));
        if directory {
            match std::fs::create_dir(&candidate) {
                Ok(()) => return Ok(candidate),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        match candidate.symlink_metadata() {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(candidate),
            Err(error) => return Err(error),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

pub(super) fn numbered_name(name: &str, index: u64) -> String {
    if index == 0 { return name.to_owned(); }
    let (stem, ext) = name.rfind('.').filter(|&i| i > 0).map_or((name, ""), |i| name.split_at(i));
    format!("{stem} ({index}){ext}")
}

pub(super) async fn exclusive_upload(session: &SftpSession, path: &str) -> Result<SftpFile, String> {
    let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
    match session.open_with_flags(path, flags).await {
        Ok(file) => Ok(file),
        Err(error) => Err(upload_create_error(session, path, error).await),
    }
}

pub(super) async fn upload_create_error(session: &SftpSession, path: &str, error: SftpError) -> String {
    if session.symlink_metadata(path).await.is_ok() {
        format!("{path} already exists")
    } else {
        format!("{path}: {error}")
    }
}

pub(super) fn file_is_missing(error: &SftpError) -> bool {
    matches!(error, SftpError::Status(status) if status.status_code == StatusCode::NoSuchFile)
}

fn entry(name: String, meta: &russh_sftp::client::fs::Metadata) -> Entry {
    Entry {
        name,
        dir: meta.is_dir(),
        link: meta.is_symlink(),
        size: meta.size.unwrap_or(0),
        modified: meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()),
        mode: meta.permissions,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct EditStamp {
    created: Option<SystemTime>,
    modified: Option<SystemTime>,
    size: u64,
    hash: u64,
}

#[derive(Default)]
struct EditWatch {
    skipped: u8,
}

impl EditWatch {
    async fn poll(&mut self, path: &Path, observed: Option<EditStamp>) -> Result<Option<EditStamp>, String> {
        if let Some(saved) = observed.filter(|_| self.skipped < 14) {
            match tokio::fs::metadata(path).await {
                Ok(meta) if saved.size == meta.len() && saved.created == meta.created().ok() && saved.modified == meta.modified().ok() => {
                    self.skipped += 1;
                    return Ok(Some(saved));
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        let stamp = edit_stamp(path).await?;
        self.skipped = 0;
        Ok(stamp)
    }
}

async fn edit_stamp(path: &Path) -> Result<Option<EditStamp>, String> {
    read_edit(path, None).await
}

async fn upload_snapshot(source: tokio::fs::File, size: u64) -> Result<tokio::fs::File, String> {
    use tokio::io::AsyncSeekExt;
    let err = |e: std::io::Error| e.to_string();
    let mut copy = crate::file_work::run(|| {
        let path = std::env::temp_dir().join(format!(".aster-upload-{:016x}", getrandom::u64().map_err(|e| std::io::Error::other(e.to_string()))?));
        let file = std::fs::File::create_new(&path)?;
        std::fs::remove_file(path)?;
        Ok::<_, std::io::Error>(tokio::fs::File::from_std(file))
    }).await?.map_err(err)?;
    let bytes = tokio::io::copy(&mut source.take(size.saturating_add(1)), &mut copy).await.map_err(err)?;
    if bytes != size { return Err(if bytes < size { "source file shrank during transfer" } else { "source file grew during transfer" }.into()); }
    copy.flush().await.map_err(err)?;
    copy.rewind().await.map_err(err)?;
    Ok(copy)
}

async fn edit_copy(path: &Path) -> Result<tokio::fs::File, String> {
    let name = path.with_file_name(format!(".aster-edit-{:016x}", getrandom::u64().map_err(|e| e.to_string())?));
    let file = crate::file_work::run(move || {
        let file = std::fs::File::create_new(&name)?;
        std::fs::remove_file(name)?;
        Ok::<_, std::io::Error>(file)
    }).await?.map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(tokio::fs::File::from_std(file))
}

async fn snapshot(path: &Path, expected: EditStamp) -> Result<Option<tokio::fs::File>, String> {
    use tokio::io::AsyncSeekExt;
    let mut copy = edit_copy(path).await?;
    if read_edit(path, Some(&mut copy)).await? != Some(expected) { return Ok(None); }
    copy.rewind().await.map_err(|e| e.to_string())?;
    Ok(Some(copy))
}

async fn read_edit(path: &Path, mut snapshot: Option<&mut tokio::fs::File>) -> Result<Option<EditStamp>, String> {
    static READERS: Semaphore = Semaphore::const_new(2);
    let _slot = READERS.acquire().await.map_err(|e| e.to_string())?;
    let error = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(error(e)),
    };
    let meta = file.metadata().await.map_err(error)?;
    let mut hash = DefaultHasher::new();
    let mut buf = vec![0; CHUNK];
    loop {
        let n = file.read(&mut buf).await.map_err(error)?;
        if n == 0 {
            break;
        }
        #[cfg(test)]
        tests::WATCH_BYTES.with(|b| b.set(b.get() + n));
        #[cfg(test)]
        if let Ok(ready) = tests::BLOCK_READ.try_with(Arc::clone) {
            ready.notify_one();
            std::future::pending::<()>().await;
        }
        if let Some(copy) = snapshot.as_mut() { copy.write_all(&buf[..n]).await.map_err(error)?; }
        hash.write(&buf[..n]);
    }
    Ok(Some(EditStamp { created: meta.created().ok(), modified: meta.modified().ok(), size: meta.len(), hash: hash.finish() }))
}

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
enum Job { Transfer(u64), Action(u64) }

const MAX_WAITING: usize = 4096;
pub(crate) const MAX_PATH_BYTES: usize = 32 * 1024 * 1024;

struct Active {
    cancel: Arc<CancellationToken>,
    queued: Option<u64>,
}

impl Request {
    pub(crate) fn path_bytes(&self) -> usize {
        match self {
            Self::Download { remote, dir, .. } | Self::Edit { remote, dir, .. } => remote.capacity() + dir.capacity(),
            Self::Upload { local, dir, .. } => local.capacity() + dir.capacity(),
            Self::PasteImage { local, .. } => local.capacity(),
            Self::List { paths, .. } => paths.capacity() * std::mem::size_of::<String>() + paths.iter().map(String::capacity).sum::<usize>(),
            Self::OpenLink { path, .. } | Self::Mkdir { path } | Self::Remove { path, .. } | Self::Chmod { path, .. } => path.capacity(),
            Self::View { remote, .. } => remote.capacity(),
            Self::Rename { from, to } => from.capacity() + to.capacity(),
            Self::Cancel { .. } => 0,
        }
    }
}

impl Jobs {
    fn forget(&mut self, job: Job, reads: &crate::sftp_reads::Queue) {
        self.active.remove(&job);
        if self.recycle && self.active.is_empty() { reads.wake.notify_one(); }
        if self.active.is_empty() && self.active.capacity() > 64 { self.active.shrink_to_fit(); }
    }

    fn take_next(&mut self) -> Option<(Job, Request, Arc<CancellationToken>)> {
        let (_, (job, request)) = self.waiting.pop_first()?;
        self.bytes -= request.path_bytes();
        let active = self.active.get_mut(&job).unwrap();
        active.queued = None;
        Some((job, request, active.cancel.clone()))
    }
}

#[derive(Default)]
struct Jobs {
    active: HashMap<Job, Active>,
    waiting: std::collections::BTreeMap<u64, (Job, Request)>,
    bytes: usize,
    dispatching: bool,
    recycle: bool,
    next: u64,
    closed: bool,
}

#[derive(Clone)]
pub struct Files {
    session: Arc<SftpSession>,
    directories: crate::sftp_dirs::Directories,
    pub(crate) replies: Sender<Reply>,
    pub(crate) reads: Arc<crate::sftp_reads::Queue>,
    running: Arc<Mutex<Jobs>>,
    slots: Arc<Semaphore>,
    #[cfg(test)]
    gates: Arc<tests::Gates>,
    writing: Arc<Registry>,
}

#[derive(Clone)]
pub(crate) struct Transfers {
    slots: Arc<Semaphore>,
    writing: Arc<Registry>,
}

pub(crate) fn transfer_slots() -> Transfers {
    Transfers { slots: Arc::new(Semaphore::new(8)), writing: Arc::default() }
}

impl Files {
    pub fn new(session: SftpSession, replies: Sender<Reply>) -> Self {
        Self::with_slots(session, replies, transfer_slots())
    }

    pub(crate) fn with_slots(session: SftpSession, replies: Sender<Reply>, transfers: Transfers) -> Self {
        let session = Arc::new(session);
        Self {
            directories: crate::sftp_dirs::Directories::new(session.clone()), session, replies, reads: Arc::default(), running: Arc::default(), slots: transfers.slots, writing: transfers.writing,
            #[cfg(test)]
            gates: Arc::default(),
        }
    }

    fn reserve_write(&self, path: &str) -> Option<Writing<'_>> {
        self.writing.reserve(path, false).ok()
    }

    pub fn handle(&self, request: Request) {
        let Err(request) = self.reads.enqueue(request, &self.replies) else {
            self.dispatch_reads();
            return;
        };
        let mut running = self.running.lock().unwrap_or_else(|error| error.into_inner());
        if let Request::Cancel { id } = request {
            let job = Job::Transfer(id);
            if let Some(active) = running.active.get(&job) {
                active.cancel.cancel();
                self.reads.edits.revoke(id);
                if let Some(key) = active.queued {
                    let (_, queued) = running.waiting.remove(&key).unwrap();
                    running.bytes -= queued.path_bytes();
                    running.forget(job, &self.reads);
                    drop(running);
                    let _ = self.replies.send(request.failure("cancelled".into()));
                }
            }
            return;
        }
        if running.closed {
            let _ = self.replies.send(request.failure("cancelled".into()));
            return;
        }
        let job = match request.transfer_id() {
            Some(id) => Job::Transfer(id),
            None => Job::Action(running.next),
        };
        if running.active.contains_key(&job) {
            drop(running);
            let _ = self.replies.send(request.failure("duplicate transfer identifier".into()));
            return;
        }
        let queued = matches!(job, Job::Transfer(_));
        if queued && (running.waiting.len() >= MAX_WAITING || request.path_bytes() > MAX_PATH_BYTES - running.bytes) {
            drop(running);
            let _ = self.replies.send(request.failure("transfer queue limit exceeded".into()));
            return;
        }
        let cancel = Arc::new(CancellationToken::new());
        let key = running.next;
        running.next = key.wrapping_add(1);
        running.active.insert(job, Active { cancel: cancel.clone(), queued: queued.then_some(key) });
        if queued {
            running.bytes += request.path_bytes();
            running.waiting.insert(key, (job, request));
            if !running.dispatching {
                running.dispatching = true;
                tokio::spawn(self.clone().dispatch());
            }
        } else {
            drop(running);
            self.start(job, request, cancel, None);
        }
    }

    async fn dispatch(self) {
        loop {
            let cancel = {
                let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
                let Some((_, &(job, _))) = running.waiting.first_key_value() else {
                    running.dispatching = false;
                    return;
                };
                let active = running.active.get_mut(&job).unwrap();
                active.queued = None;
                active.cancel.clone()
            };
            #[cfg(test)]
            self.gates.waiting.notify_one();
            let slot = self.slot(&cancel).await;
            let (job, request, cancel) = {
                let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
                running.take_next().unwrap()
            };
            match slot {
                Ok(slot) => self.start(job, request, cancel, Some(slot)),
                Err(error) => {
                    self.running.lock().unwrap_or_else(|e| e.into_inner()).forget(job, &self.reads);
                    let _ = self.replies.send(request.failure(error));
                }
            }
        }
    }

    async fn slot(&self, cancel: &CancellationToken) -> Result<OwnedSemaphorePermit, String> {
        until_cancelled(cancel, async {
            self.slots.clone().acquire_owned().await.map_err(|e| e.to_string())
        }).await
    }

    fn start(&self, job: Job, request: Request, cancel: Arc<CancellationToken>, slot: Option<OwnedSemaphorePermit>) {
        let me = self.clone();
        tokio::spawn(async move {
            let reply = me.run(&request, &cancel, slot).await.unwrap_or_else(|error| request.failure(error));
            me.running.lock().unwrap_or_else(|e| e.into_inner()).forget(job, &me.reads);
            let _ = me.replies.send(reply);
        });
    }

    #[cfg(test)]
    pub(super) fn cancel_all(&self) {
        self.reads.close();
        self.cancel_jobs();
    }

    pub(super) fn recycle_pending(&self) -> bool {
        let jobs = self.running.lock().unwrap_or_else(|e| e.into_inner());
        jobs.recycle && jobs.active.is_empty()
    }

    fn recycle_when_idle(&self) {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).recycle = true;
    }

    pub(super) fn retire(&self) {
        self.reads.retire();
        self.cancel_jobs();
    }

    fn cancel_jobs(&self) {
        let mut running = self.running.lock().unwrap_or_else(|error| error.into_inner());
        running.closed = true;
        for active in running.active.values() { active.cancel.cancel(); }
    }

    async fn listing(&self, id: u64, path: &str, cancel: &Arc<CancellationToken>) -> Result<Reply, String> {
        let wanted = if path.is_empty() || path == "~" { "." } else { path };
        let path = self.session.canonicalize(wanted).await.map_err(|e| e.to_string())?;
        let directory = self.directories.list(&path).await?;
        let reads = self.reads.clone();
        let request = cancel.clone();
        #[cfg(test)]
        let gates = self.gates.clone();
        crate::file_work::listing(cancel, move |stop| {
            let stale = || reads.navigation_replaced(&request) || stop.is_cancelled() || request.is_cancelled();
            let mut entries = Vec::new();
            let mut bytes = 0;
            for (i, item) in directory.enumerate() {
                if i % 256 == 0 && stale() { return Err("cancelled".into()); }
                let name = item.file_name();
                if !remote_component(&name) || name.chars().any(char::is_control) { continue; }
                bytes += name.capacity() + std::mem::size_of::<Entry>();
                if bytes > MAX_PATH_BYTES { return Err("SFTP directory limit exceeded".into()); }
                entries.push(entry(name, &item.metadata()));
            }
            if stale() { return Err("cancelled".into()); }
            #[cfg(test)]
            if let Some(record) = &gates.sorting { record.send(std::thread::current().id()).unwrap(); }
            sort(&mut entries);
            if stale() { return Err("cancelled".into()); }
            Ok(Reply::Listing { id, path, entries })
        }).await
    }

    pub(crate) async fn run(&self, request: &Request, cancel: &Arc<CancellationToken>, slot: Option<OwnedSemaphorePermit>) -> Result<Reply, String> {
        if cancel.is_cancelled() { return Err("cancelled".into()); }
        let s = &self.session;
        let err = |e: russh_sftp::client::error::Error| e.to_string();
        match request {
            Request::List { id, paths } => {
                let mut error = String::new();
                for path in paths {
                    match self.listing(*id, path, cancel).await {
                        Ok(reply) => return Ok(reply),
                        Err(e) => error = e,
                    }
                }
                Err(error)
            }
            Request::OpenLink { id, path } => {
                let meta = s.metadata(path).await.map_err(err)?;
                if meta.is_dir() {
                    self.listing(*id, path, cancel).await
                } else if meta.is_regular() {
                    Ok(Reply::LinkFile { id: *id, path: path.clone() })
                } else {
                    Err(format!("{path} is not a regular file"))
                }
            }
            Request::Mkdir { path } => {
                let _guard = self.writing.action(path, true)?;
                s.create_dir(path.clone()).await.map_err(err)?;
                _guard.changed();
                Ok(Reply::Changed { dir: parent(path) })
            }
            Request::Remove { path, dir } => {
                let mut batch = Batch::new(self.writing.action(path, *dir)?);
                if *dir {
                    crate::sftp_tree::remove_with_cancel(s, path, Some(cancel), batch, Some(&self.directories)).await?;
                } else {
                    batch.apply(s.remove_file(path.clone())).await.map_err(err)?;
                }
                Ok(Reply::Changed { dir: parent(path) })
            }
            Request::Rename { from, to } => {
                let _from = self.writing.action(from, true)?;
                let _to = self.writing.action(to, true)?;
                s.rename(from, to).await.map_err(err)?;
                _from.changed();
                _to.changed();
                Ok(Reply::Changed { dir: parent(from) })
            }
            Request::Chmod { path, mode, recursive } => {
                let batch = Batch::new(self.writing.action(path, *recursive)?);
                crate::sftp_tree::chmod_with_cancel(s, path, *mode, *recursive, Some(cancel), batch, Some(&self.directories)).await?;
                Ok(Reply::Changed { dir: parent(path) })
            }
            Request::View { remote, preview, target } => {
                let meta = s.metadata(remote).await.map_err(err)?;
                let refusal = |error| Ok(Reply::Viewed { remote: remote.clone(), preview: *preview, target: *target, result: Err(error) });
                if !meta.is_regular() { return refusal(ViewError::RegularFile); }
                let mut file = s.open(remote).await.map_err(err)?;
                let mut header = [0; 8];
                let mut count = 0;
                while count < header.len() {
                    let read = file.read(&mut header[count..]).await.map_err(|e| e.to_string())?;
                    if read == 0 { break; }
                    count += read;
                }
                let image = header[..count].starts_with(b"\x89PNG\r\n\x1a\n") || header[..count].starts_with(&[0xff, 0xd8]);
                let limit: u64 = match (preview, image) { (true, true) => 4 << 20, (true, false) => 256 << 10, (false, true) => 128 << 20, (false, false) => 8 << 20 };
                if meta.size.is_some_and(|size| size > limit) { return refusal(ViewError::Limit(limit >> 10)); }
                let result = crate::sftp_reads::read_body(file, &header[..count], limit as usize).await;
                Ok(Reply::Viewed { remote: remote.clone(), preview: *preview, target: *target, result })
            }
            Request::Download { id, remote, dir, choice } => {
                let meta = until_cancelled(cancel, async { s.symlink_metadata(remote).await.map_err(err) }).await?;
                if meta.is_dir() && !meta.is_symlink() {
                    let mut progress = self.progress(*id);
                    let local = crate::sftp_tree::download_with_cancel(s, remote, dir, &mut progress, Some(cancel), Some(&self.directories)).await?;
                    return Ok(Reply::Downloaded { id: *id, local });
                }
                self.download(*id, remote, dir, cancel, *choice).await
            }
            Request::Upload { id, local, dir, choice } => self.upload(*id, local, dir, cancel, *choice, false).await,
            Request::PasteImage { id, local } => self.upload(*id, local, "/tmp", cancel, Collision::KeepBoth, true).await,
            Request::Edit { id, remote, dir } => self.edit(*id, remote, dir, cancel, slot).await,
            Request::Cancel { .. } => Err("nothing to cancel".into()),
        }
    }

    fn progress(&self, id: u64) -> Reporter {
        Reporter::new(self.replies.clone(), id)
    }

    async fn edit(&self, id: u64, remote: &str, dir: &Path, cancel: &Arc<CancellationToken>, slot: Option<OwnedSemaphorePermit>) -> Result<Reply, String> {
        let mut attrs = self.session.symlink_metadata(remote).await.map_err(|e| format!("{remote}: {e}"))?;
        let destination = if attrs.is_symlink() {
            let path = self.session.canonicalize(remote).await.map_err(|e| format!("{remote}: {e}"))?;
            attrs = self.session.symlink_metadata(&path).await.map_err(|e| format!("{path}: {e}"))?;
            path
        } else { remote.to_owned() };
        let mut revision = self.writing.watch(&destination);
        let claim = self.reads.edits.reserve(id, cancel)?;
        let folder = dir.join(id.to_string());
        let root = dir.to_owned();
        let _held = crate::file_work::run(move || crate::edit_copies::hold(&root)).await?.map_err(|e| e.to_string())?;
        let created = match tokio::fs::create_dir(&folder).await {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(e.to_string()),
        };
        let prepare = async {
            let Reply::Downloaded { local, .. } = self.download(id, remote, &folder, cancel, Collision::KeepBoth).await? else {
                return Err("download failed".to_owned());
            };
            drop(slot);
            let result = async {
                let stamp = until_cancelled(cancel, async {
                    let mut copy = edit_copy(&local).await?;
                    let stamp = read_edit(&local, Some(&mut copy)).await?.ok_or_else(|| format!("{}: file disappeared", local.display()))?;
                    copy.flush().await.map_err(|e| e.to_string())?;
                    Ok((stamp, EditBase::new(attrs, copy)))
                }).await?;
                claim.hand_over(&self.replies, &local, cancel, Duration::from_secs(30)).await?;
                Ok::<_, String>(stamp)
            }.await;
            if result.is_err() { crate::sftp_edits::discard(&local).await; }
            Ok((local, result?))
        }.await;
        if created && prepare.is_err() { let _ = tokio::fs::remove_dir(&folder).await; }
        let (local, (stamp, mut base)) = prepare?;
        let mut observed = Some(stamp);
        let mut last_error = None;
        let mut last_seen = observed;
        let mut watch = EditWatch::default();
        let mut retries_left = None;
        let report_error = |last_error: &mut Option<String>, error: String| {
            if last_error.as_ref() != Some(&error) {
                let _ = self.replies.send(Reply::SaveFailed { id, error: error.clone() });
                *last_error = Some(error);
            }
        };
        loop {
            until_cancelled(cancel, async { tokio::time::sleep(EDIT_POLL).await; Ok(()) }).await?;
            #[cfg(test)]
            if let Some((ready, resume)) = &self.gates.poll {
                ready.notify_one();
                until_cancelled(cancel, async { resume.notified().await; Ok(()) }).await?;
            }
            let now = match until_cancelled(cancel, async { Ok(watch.poll(&local, last_seen).await) }).await? {
                Ok(Some(now)) => now,
                Ok(None) => continue,
                Err(error) => { report_error(&mut last_error, error); continue; }
            };
            if last_seen.replace(now) != Some(now) {
                last_error = None;
                retries_left = None;
            }
            if observed == Some(now) { continue; }
            let retries = match retries_left {
                Some(0) => continue,
                Some(remaining) => remaining - 1,
                None => {
                    until_cancelled(cancel, async { tokio::time::sleep(EDIT_POLL).await; Ok(()) }).await?;
                    3
                }
            };
            #[cfg(test)]
            self.gates.saving.notify_one();
            let _slot = self.slot(cancel).await?;
            let source = until_cancelled(cancel, async { Ok(snapshot(&local, now).await) }).await?;
            let source = match source {
                Ok(Some(file)) => file,
                Ok(None) => {
                    last_seen = None;
                    retries_left = None;
                    #[cfg(test)]
                    self.gates.checked.notify_one();
                    continue;
                }
                Err(error) => { report_error(&mut last_error, error); continue; }
            };
            match self.save_revision(source, &destination, cancel, Some((&mut revision, &mut base))).await {
                Ok(atomic) => {
                    observed = Some(now);
                    retries_left = None;
                    last_error = None;
                    let _ = self.replies.send(Reply::Saved { id, remote: remote.to_owned(), atomic });
                }
                Err(error) => {
                    if cancel.is_cancelled() { return Err("cancelled".into()); }
                    if error.risk == SaveRisk::Indeterminate {
                        report_error(&mut last_error, error.message.clone());
                        return Err(error.message);
                    }
                    if error.risk == SaveRisk::Incomplete { observed = None; }
                    retries_left = Some(if matches!(error.risk, SaveRisk::Busy | SaveRisk::Incomplete) { retries } else { 0 });
                    report_error(&mut last_error, error.message);
                }
            }
        }
    }

    #[cfg(test)]
    async fn put(&self, source: tokio::fs::File, remote: &str, cancel: &CancellationToken) -> Result<bool, SaveError> {
        self.save_revision(source, remote, cancel, None).await
    }

    async fn save_revision(&self, mut source: tokio::fs::File, remote: &str, cancel: &CancellationToken, mut edit: Option<(&mut crate::sftp_writes::Revision<'_>, &mut EditBase)>) -> Result<bool, SaveError> {
        let reservation = self.reserve_write(remote).ok_or_else(|| SaveError { message: format!("{remote}: upload in progress"), risk: SaveRisk::Busy })?;
        if edit.as_ref().is_some_and(|(r, _)| !r.current()) {
            return Err(format!("{remote}: target changed during upload").into());
        }
        let base = edit.as_mut().map(|(_, base)| &mut **base);
        let result = crate::sftp_publish::publish_from(&self.session, remote, cancel, base, (), async |()| Ok(()), async |(), target| {
            tokio::io::copy(&mut source, target).await.map(|_| ()).map_err(|e| format!("{remote}: {e}"))
        }).await;
        if result.as_ref().is_err_and(|e| e.risk == SaveRisk::Indeterminate) {
            self.recycle_when_idle();
            reservation.changed();
        } else if result.is_ok() || result.as_ref().is_err_and(|e| e.risk == SaveRisk::Incomplete) {
            reservation.changed();
            if let Some((revision, base)) = edit {
                if let Err(detail) = base.advance(&self.session, remote, source, result.is_err()).await {
                    let message = result.err().map_or_else(|| detail.clone(), |e| format!("{}; {detail}", e.message));
                    return Err(SaveError { message, risk: SaveRisk::Indeterminate });
                }
                revision.advance();
            }
        }
        result
    }

    async fn download(&self, id: u64, remote: &str, dir: &Path, cancel: &Arc<CancellationToken>, choice: Collision) -> Result<Reply, String> {
        let meta = until_cancelled(cancel, async { self.session.metadata(remote).await.map_err(|e| e.to_string()) }).await?;
        if !meta.is_regular() { return Err(format!("{remote} is not a regular file")); }
        let total = meta.size;
        let mut source = until_cancelled(cancel, async { self.session.open(remote).await.map_err(|e| e.to_string()) }).await?;
        use crate::download_target::{Destination, Target};
        let (directory, name) = (dir.to_owned(), local_name(remote));
        let destination = crate::file_work::cancellable(Some(cancel), move |stop| {
            Target::reserve_with(&directory, &name, choice, Some(stop))
                .map_err(|e| if stop.is_cancelled() { "cancelled".into() } else { format!("{}: {e}", directory.display()) })
        }).await?;
        let (target, file) = match destination {
            Destination::Collision { local, replaceable } => return Ok(Reply::Collision { id, local, replaceable }),
            Destination::File(target, file) => (target, file),
        };
        let mut file = tokio::fs::File::from_std(file);
        let copied = until_cancelled(cancel, self.copy(id, &mut source, &mut file, total)).await;
        drop(file);
        let directory = dir.to_owned();
        #[cfg(test)]
        if let Some((ready, resume)) = &self.gates.commit {
            ready.notify_one();
            resume.notified().await;
        }
        let cancel = cancel.clone();
        let local = crate::file_work::run(move || {
            copied?;
            if cancel.is_cancelled() { return Err("cancelled".to_owned()); }
            target.finish().map_err(|e| format!("{}: {e}", directory.display()))
        }).await??;
        Ok(Reply::Downloaded { id, local })
    }

    async fn upload(&self, id: u64, local: &Path, dir: &str, cancel: &CancellationToken, choice: Collision, private: bool) -> Result<Reply, String> {
        let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or("not a file")?;
        let meta = tokio::fs::metadata(local).await.map_err(|e| format!("{}: {e}", local.display()))?;
        if meta.is_dir() && tokio::fs::symlink_metadata(local).await.map_err(|e| format!("{}: {e}", local.display()))?.is_symlink() {
            return Err(format!("{name}: symbolic link"));
        }
        if !meta.is_file() && !meta.is_dir() {
            return Err(format!("{name} is not a regular file"));
        }
        for index in 0..NAME_ATTEMPTS {
            if cancel.is_cancelled() { return Err("cancelled".into()); }
            let remote = join(dir, &numbered_name(&name, index));
            let reservation = match self.writing.reserve(&remote, meta.is_dir()) {
                Ok(guard) => guard,
                Err(false) if choice == Collision::KeepBoth => continue,
                Err(_) => return Ok(Reply::UploadCollision { id, remote, replaceable: false }),
            };
            let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
            let opened = if meta.is_dir() {
                self.session.create_dir(&remote).await.map(|()| None)
            } else {
                let mut attrs = russh_sftp::protocol::FileAttributes::empty();
                if private { attrs.permissions = Some(0o600); }
                self.session.open_with_flags_and_attributes(&remote, flags, attrs).await.map(Some)
            };
            match opened {
                Ok(None) => {
                    let result = crate::sftp_tree::upload_reserved(&self.session, local, &remote, &mut self.progress(id), cancel).await;
                    reservation.changed();
                    result?;
                    return Ok(Reply::Uploaded { id, remote });
                }
                Ok(Some(target)) => self.upload_new_file(id, local, &remote, target, meta.len(), cancel).await?,
                Err(e) => {
                    if crate::sftp_publish::uncertain(&e) {
                        self.recycle_when_idle();
                        reservation.changed();
                        return Err(crate::sftp_publish::mutation_error(&remote, e).message);
                    }
                    let old = self.session.symlink_metadata(&remote).await.map_err(|_| format!("{remote}: {e}"))?;
                    if choice == Collision::KeepBoth { continue; }
                    let replaceable = meta.is_file() && old.is_regular() && !old.is_symlink();
                    if !replaceable || choice != Collision::Overwrite {
                        return Ok(Reply::UploadCollision { id, remote: remote.clone(), replaceable });
                    }
                    let source = tokio::fs::File::open(local).await.map_err(|e| format!("{}: {e}", local.display()))?;
                    crate::sftp_publish::publish_from(&self.session, &remote, cancel, None, source, async |file| upload_snapshot(file, meta.len()).await, async |mut source, target| {
                        self.copy(id, &mut source, target, Some(meta.len())).await
                    }).await.map_err(|error| {
                        if error.risk == SaveRisk::Indeterminate { self.recycle_when_idle(); }
                        if matches!(error.risk, SaveRisk::Incomplete | SaveRisk::Indeterminate) { reservation.changed(); }
                        error.message
                    })?;
                }
            }
            reservation.changed();
            return Ok(Reply::Uploaded { id, remote });
        }
        Err("too many upload name collisions".into())
    }

    async fn upload_new_file(&self, id: u64, local: &Path, remote: &str, mut target: SftpFile, total: u64, cancel: &CancellationToken) -> Result<(), String> {
        let result = until_cancelled(cancel, async {
            let mut source = tokio::fs::File::open(local).await.map_err(|e| format!("{}: {e}", local.display()))?;
            self.copy(id, &mut source, &mut target, Some(total)).await?;
            target.shutdown().await.map_err(|e| e.to_string())
        }).await;
        if let Err(e) = result {
            let _ = target.shutdown().await;
            drop(target);
            if let Err(cleanup) = self.session.remove_file(remote).await {
                if !file_is_missing(&cleanup) { return Err(format!("{e}; {remote}: cleanup failed: {cleanup}")); }
            }
            return Err(e);
        }
        Ok(())
    }

    async fn copy<R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(&self, id: u64, from: &mut R, to: &mut W, total: Option<u64>) -> Result<(), String> {
        let mut progress = self.progress(id);
        let mut transfer = Transfer::new(&mut progress, total);
        transfer.copy(from, to, total).await.map_err(|e| e.to_string())?;
        #[cfg(test)]
        if let Some((ready, resume)) = &self.gates.copies {
            ready.send(transfer.capacity()).unwrap();
            resume.acquire().await.unwrap().forget();
        }
        to.flush().await.map_err(|e| e.to_string())?;
        transfer.finish();
        Ok(())
    }
}

pub(super) async fn until_cancelled<T>(cancel: &CancellationToken, transfer: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err("cancelled".into()),
        reply = transfer => reply,
    }
}

#[cfg(test)]
#[path = "../test/sftp.rs"]
mod tests;
