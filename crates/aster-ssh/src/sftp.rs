use crate::sftp_publish::{SaveError, SaveRisk};
use crossbeam_channel::Sender;
use aster_proto::download::Collision;
use russh_sftp::client::SftpSession;
use russh_sftp::client::{error::Error as SftpError, fs::File as SftpFile};
use russh_sftp::protocol::{OpenFlags, StatusCode};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::hash::{DefaultHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use crate::sftp_transfer::{CHUNK, Reporter, Transfer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

const EDIT_POLL: Duration = if cfg!(test) { Duration::from_millis(60) } else { Duration::from_secs(1) };

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub link: bool,
    pub size: u64,
    pub modified: Option<u64>,
    pub mode: Option<u32>,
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
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\']) && !name.chars().any(char::is_control)
}

fn device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ').to_ascii_uppercase();
    let port = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"));
    matches!(stem.as_str(), "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$")
        || port.is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
}

pub fn local_name(remote: &str) -> String {
    let name: String = file_name(remote).chars().map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c }).collect();
    let name = name.trim_end_matches(['.', ' ']).to_owned();
    if name.is_empty() {
        "download".into()
    } else if device_name(&name) {
        format!("_{name}")
    } else {
        name
    }
}

pub(super) const NAME_ATTEMPTS: u64 = 4096;

pub(super) fn cancelled(cancel: &Notify) -> bool {
    let mut pending = std::pin::pin!(cancel.notified());
    if pending.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())).is_pending() { return false; }
    cancel.notify_one();
    true
}

pub fn unique(dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    reserve_name(dir, name, false, None)
}

pub(super) fn reserve_name(dir: &Path, name: &str, directory: bool, cancel: Option<&Notify>) -> std::io::Result<PathBuf> {
    let safe = local_name(name);
    for index in 0..NAME_ATTEMPTS {
        if cancel.is_some_and(cancelled) { return Err(std::io::ErrorKind::Interrupted.into()); }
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

pub fn sort(entries: &mut [Entry]) {
    entries.sort_by_cached_key(|entry| (!entry.dir, entry.name.to_lowercase(), entry.name.clone()));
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

async fn snapshot(path: &Path, expected: EditStamp) -> Result<Option<tokio::fs::File>, String> {
    use tokio::io::AsyncSeekExt;
    let name = path.with_file_name(format!(".aster-edit-{:016x}", getrandom::u64().map_err(|e| e.to_string())?));
    let file = crate::file_work::run(move || {
        let file = std::fs::File::create_new(&name)?;
        std::fs::remove_file(name)?;
        Ok::<_, std::io::Error>(file)
    }).await?.map_err(|e| format!("{}: {e}", path.display()))?;
    let mut copy = tokio::fs::File::from_std(file);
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
const MAX_PATH_BYTES: usize = 32 * 1024 * 1024;

struct Active {
    cancel: Arc<Notify>,
    queued: Option<u64>,
}

impl Request {
    fn path_bytes(&self) -> usize {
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
    fn forget(&mut self, job: Job) {
        self.active.remove(&job);
        if self.active.is_empty() && self.active.capacity() > 64 { self.active.shrink_to_fit(); }
    }

    fn take_next(&mut self) -> Option<(Job, Request, Arc<Notify>)> {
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
    next: u64,
    closed: bool,
}

#[derive(Clone)]
pub struct Files {
    session: Arc<SftpSession>,
    replies: Sender<Reply>,
    running: Arc<Mutex<Jobs>>,
    slots: Arc<Semaphore>,
    #[cfg(test)]
    gates: Arc<tests::Gates>,
    writing: Arc<Mutex<HashSet<String>>>,
}

struct Writing<'a> {
    paths: &'a Mutex<HashSet<String>>,
    path: &'a str,
}

impl Drop for Writing<'_> {
    fn drop(&mut self) { self.paths.lock().unwrap_or_else(|e| e.into_inner()).remove(self.path); }
}

pub(crate) fn transfer_slots() -> Arc<Semaphore> { Arc::new(Semaphore::new(8)) }

impl Files {
    pub fn new(session: SftpSession, replies: Sender<Reply>) -> Self {
        Self::with_slots(session, replies, transfer_slots())
    }

    pub(crate) fn with_slots(session: SftpSession, replies: Sender<Reply>, slots: Arc<Semaphore>) -> Self {
        Self {
            session: Arc::new(session), replies, running: Arc::default(), slots, writing: Arc::default(),
            #[cfg(test)]
            gates: Arc::default(),
        }
    }

    fn reserve_write<'a>(&'a self, path: &'a str) -> Option<Writing<'a>> {
        if self.writing.lock().unwrap_or_else(|e| e.into_inner()).insert(path.into()) {
            Some(Writing { paths: &self.writing, path })
        } else { None }
    }

    pub fn handle(&self, request: Request) {
        let mut running = self.running.lock().unwrap_or_else(|error| error.into_inner());
        if let Request::Cancel { id } = request {
            let job = Job::Transfer(id);
            if let Some(active) = running.active.get(&job) {
                active.cancel.notify_one();
                if let Some(key) = active.queued {
                    let (_, queued) = running.waiting.remove(&key).unwrap();
                    running.bytes -= queued.path_bytes();
                    running.forget(job);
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
        let cancel = Arc::new(Notify::new());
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
                    self.running.lock().unwrap_or_else(|e| e.into_inner()).forget(job);
                    let _ = self.replies.send(request.failure(error));
                }
            }
        }
    }

    async fn slot(&self, cancel: &Notify) -> Result<OwnedSemaphorePermit, String> {
        until_cancelled(cancel, async {
            self.slots.clone().acquire_owned().await.map_err(|e| e.to_string())
        }).await
    }

    fn start(&self, job: Job, request: Request, cancel: Arc<Notify>, slot: Option<OwnedSemaphorePermit>) {
        let me = self.clone();
        tokio::spawn(async move {
            let reply = me.run(&request, &cancel, slot).await.unwrap_or_else(|error| request.failure(error));
            me.running.lock().unwrap_or_else(|e| e.into_inner()).forget(job);
            let _ = me.replies.send(reply);
        });
    }

    pub(super) fn cancel_all(&self) {
        let mut running = self.running.lock().unwrap_or_else(|error| error.into_inner());
        running.closed = true;
        for active in running.active.values() { active.cancel.notify_one(); }
    }

    async fn listing(&self, id: u64, path: &str) -> Result<Reply, String> {
        let wanted = if path.is_empty() || path == "~" { "." } else { path };
        let path = self.session.canonicalize(wanted).await.map_err(|e| e.to_string())?;
        let mut entries: Vec<Entry> = self.session.read_dir(path.clone()).await.map_err(|e| e.to_string())?
            .filter(|e| remote_component(&e.file_name()))
            .map(|e| entry(e.file_name(), &e.metadata())).collect();
        sort(&mut entries);
        Ok(Reply::Listing { id, path, entries })
    }

    async fn run(&self, request: &Request, cancel: &Arc<Notify>, slot: Option<OwnedSemaphorePermit>) -> Result<Reply, String> {
        if cancelled(cancel) { return Err("cancelled".into()); }
        let s = &self.session;
        let err = |e: russh_sftp::client::error::Error| e.to_string();
        match request {
            Request::List { id, paths } => {
                let mut error = String::new();
                for path in paths {
                    match self.listing(*id, path).await {
                        Ok(reply) => return Ok(reply),
                        Err(e) => error = e,
                    }
                }
                Err(error)
            }
            Request::OpenLink { id, path } => {
                let meta = s.metadata(path).await.map_err(err)?;
                if meta.is_dir() {
                    self.listing(*id, path).await
                } else if meta.is_regular() {
                    Ok(Reply::LinkFile { id: *id, path: path.clone() })
                } else {
                    Err(format!("{path} is not a regular file"))
                }
            }
            Request::Mkdir { path } => {
                s.create_dir(path.clone()).await.map_err(err)?;
                Ok(Reply::Changed { dir: parent(path) })
            }
            Request::Remove { path, dir } => {
                if *dir {
                    crate::sftp_tree::remove_with_cancel(s, path, Some(cancel)).await?;
                } else {
                    s.remove_file(path.clone()).await.map_err(err)?;
                }
                Ok(Reply::Changed { dir: parent(path) })
            }
            Request::Rename { from, to } => {
                s.rename(from, to).await.map_err(err)?;
                Ok(Reply::Changed { dir: parent(from) })
            }
            Request::Chmod { path, mode, recursive } => {
                crate::sftp_tree::chmod_with_cancel(s, path, *mode, *recursive, Some(cancel)).await?;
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
                let mut bytes = header[..count].to_vec();
                file.take(limit + 1 - count as u64).read_to_end(&mut bytes).await.map_err(|e| e.to_string())?;
                if bytes.len() as u64 > limit { return refusal(ViewError::Limit(limit >> 10)); }
                Ok(Reply::Viewed { remote: remote.clone(), preview: *preview, target: *target, result: Ok(bytes) })
            }
            Request::Download { id, remote, dir, choice } => {
                let meta = until_cancelled(cancel, async { s.symlink_metadata(remote).await.map_err(err) }).await?;
                if meta.is_dir() && !meta.is_symlink() {
                    let mut progress = self.progress(*id);
                    let local = crate::sftp_tree::download_with_cancel(s, remote, dir, &mut progress, Some(cancel)).await?;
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

    async fn edit(&self, id: u64, remote: &str, dir: &Path, cancel: &Arc<Notify>, slot: Option<OwnedSemaphorePermit>) -> Result<Reply, String> {
        let destination = if self.session.symlink_metadata(remote).await.map_err(|e| format!("{remote}: {e}"))?.is_symlink() {
            self.session.canonicalize(remote).await.map_err(|e| format!("{remote}: {e}"))?
        } else { remote.to_owned() };
        let Reply::Downloaded { local, .. } = self.download(id, remote, &dir.join(id.to_string()), cancel, Collision::KeepBoth).await? else {
            return Err("download failed".into());
        };
        drop(slot);
        let prepared = until_cancelled(cancel, async {
            edit_stamp(&local).await?.ok_or_else(|| format!("{}: file disappeared", local.display()))
        }).await;
        let mut observed = match prepared {
            Ok(stamp) => Some(stamp),
            Err(error) => {
                let _ = tokio::fs::remove_file(&local).await;
                if let Some(parent) = local.parent() { let _ = tokio::fs::remove_dir(parent).await; }
                return Err(error);
            }
        };
        let _ = self.replies.send(Reply::Editing { id, local: local.clone() });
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
            match self.put(source, &destination, cancel).await {
                Ok(atomic) => {
                    observed = Some(now);
                    retries_left = None;
                    last_error = None;
                    let _ = self.replies.send(Reply::Saved { id, remote: remote.to_owned(), atomic });
                }
                Err(error) => {
                    if cancelled(cancel) { return Err("cancelled".into()); }
                    if error.risk == SaveRisk::Incomplete { observed = None; }
                    retries_left = Some(if error.risk == SaveRisk::Unchanged { 0 } else { retries });
                    report_error(&mut last_error, error.message);
                }
            }
        }
    }

    async fn put(&self, mut source: tokio::fs::File, remote: &str, cancel: &Notify) -> Result<bool, SaveError> {
        let _reservation = self.reserve_write(remote).ok_or_else(|| SaveError { message: format!("{remote}: upload in progress"), risk: SaveRisk::Busy })?;
        crate::sftp_publish::publish(&self.session, remote, cancel, async |target| {
            tokio::io::copy(&mut source, target).await.map(|_| ()).map_err(|e| format!("{remote}: {e}"))
        }).await
    }

    async fn download(&self, id: u64, remote: &str, dir: &Path, cancel: &Arc<Notify>, choice: Collision) -> Result<Reply, String> {
        let meta = until_cancelled(cancel, async { self.session.metadata(remote).await.map_err(|e| e.to_string()) }).await?;
        if !meta.is_regular() { return Err(format!("{remote} is not a regular file")); }
        let total = meta.size;
        let mut source = until_cancelled(cancel, async { self.session.open(remote).await.map_err(|e| e.to_string()) }).await?;
        use crate::download_target::{Destination, Target};
        let (directory, name) = (dir.to_owned(), local_name(remote));
        let destination = crate::file_work::cancellable(Some(cancel), move |stop| {
            Target::reserve_with(&directory, &name, choice, Some(stop))
                .map_err(|e| if cancelled(stop) { "cancelled".into() } else { format!("{}: {e}", directory.display()) })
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
            if cancelled(&cancel) { return Err("cancelled".to_owned()); }
            target.finish().map_err(|e| format!("{}: {e}", directory.display()))
        }).await??;
        Ok(Reply::Downloaded { id, local })
    }

    async fn upload(&self, id: u64, local: &Path, dir: &str, cancel: &Notify, choice: Collision, private: bool) -> Result<Reply, String> {
        let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or("not a file")?;
        let meta = tokio::fs::metadata(local).await.map_err(|e| format!("{}: {e}", local.display()))?;
        if meta.is_dir() && tokio::fs::symlink_metadata(local).await.map_err(|e| format!("{}: {e}", local.display()))?.is_symlink() {
            return Err(format!("{name}: symbolic link"));
        }
        if !meta.is_file() && !meta.is_dir() {
            return Err(format!("{name} is not a regular file"));
        }
        for index in 0..NAME_ATTEMPTS {
            if cancelled(cancel) { return Err("cancelled".into()); }
            let remote = join(dir, &numbered_name(&name, index));
            let Some(reservation) = self.reserve_write(&remote) else {
                if choice == Collision::KeepBoth { continue; }
                return Ok(Reply::UploadCollision { id, remote, replaceable: false });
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
                Ok(None) => crate::sftp_tree::upload_reserved(&self.session, local, &remote, &mut self.progress(id), cancel).await?,
                Ok(Some(target)) => self.upload_new_file(id, local, &remote, target, meta.len(), cancel).await?,
                Err(e) => {
                    let old = self.session.symlink_metadata(&remote).await.map_err(|_| format!("{remote}: {e}"))?;
                    if choice == Collision::KeepBoth { continue; }
                    let replaceable = meta.is_file() && old.is_regular() && !old.is_symlink();
                    if !replaceable || choice != Collision::Overwrite {
                        return Ok(Reply::UploadCollision { id, remote: remote.clone(), replaceable });
                    }
                    let mut source = tokio::fs::File::open(local).await.map_err(|e| format!("{}: {e}", local.display()))?;
                    crate::sftp_publish::publish(&self.session, &remote, cancel, async |target| {
                        self.copy(id, &mut source, target, Some(meta.len())).await
                    }).await.map_err(|error| error.message)?;
                }
            }
            drop(reservation);
            return Ok(Reply::Uploaded { id, remote });
        }
        Err("too many upload name collisions".into())
    }

    async fn upload_new_file(&self, id: u64, local: &Path, remote: &str, mut target: SftpFile, total: u64, cancel: &Notify) -> Result<(), String> {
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
        let mut transfer = Transfer::new(&mut progress, Some(total.unwrap_or_default()));
        transfer.copy(from, to).await.map_err(|e| e.to_string())?;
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

pub(super) async fn until_cancelled<T>(cancel: &Notify, transfer: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::select! {
        biased;
        _ = cancel.notified() => {
            cancel.notify_one();
            Err("cancelled".into())
        }
        reply = transfer => reply,
    }
}

#[cfg(test)]
#[path = "../test/sftp.rs"]
mod tests;
