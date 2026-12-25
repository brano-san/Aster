use aster_core::update::{base64_decode, error_cancelled, error_missing, error_off, error_signature, is_local, local_path, percent, Release, UpdateEvent, UpdateRequest, CURRENT, MANIFEST_URL, PLATFORM};
use aster_platform::{Platform, PlatformError, WindowId};
use crate::update_metadata::{authenticate, MAX_ARCHIVE, MAX_DESCRIPTION};
use crossbeam_channel::{unbounded, Receiver, Sender};
use ed25519_dalek::{Signature, VerifyingKey};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub const PUBLIC_KEY: &str = "ck84ndereTC9qrwgBubjDGa8ciOcAwTxMlPxe5Rt3rE=";
pub const BINARY: &str = if cfg!(windows) { "aster.exe" } else { "aster" };
pub const INSTALL_ELEVATED: &str = "--install-update";
const RESTARTED_FROM: &str = "ASTER_RESTARTED_FROM";
const LOCAL_MANIFEST: &str = "ASTER_UPDATE_MANIFEST";
const QUIET_RUNS: [&str; 2] = ["ASTER_NO_UPDATE", "ASTER_CAPTURE"];
use crate::update_files::{exclusive, unique, swap, Installation};

pub(crate) const OLD_SLOTS: usize = 8;
const PROBE: &str = ".aster-update-probe";
const EXIT_WAIT: Duration = Duration::from_secs(30);
const CANCELLED: i64 = 1223;
const CHUNK: usize = 64 * 1024;

static RESTARTED: AtomicBool = AtomicBool::new(false);
static RELAUNCH: OnceLock<PathBuf> = OnceLock::new();

pub type Wake = Arc<dyn Fn() + Send + Sync>;

pub enum Reply {
    Ui(UpdateEvent),
    Restart(PathBuf, Arc<Release>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    ReadOnly(String),
    Failed(String),
}

pub fn network_allowed() -> bool {
    QUIET_RUNS.iter().all(|v| std::env::var_os(v).is_none())
}

pub fn decide(manifest: &[u8], platform: &str, current: &str, local: bool) -> Result<Option<Release>, String> {
    crate::update_metadata::decide(manifest, platform, current, local, PUBLIC_KEY)
}

pub fn verify(bytes: &[u8], signature: &str, public_key: &str) -> Result<(), String> {
    let key = base64_decode(public_key).and_then(|k| <[u8; 32]>::try_from(k).ok()).and_then(|k| VerifyingKey::from_bytes(&k).ok()).ok_or_else(error_signature)?;
    let signature = base64_decode(signature).and_then(|s| Signature::from_slice(&s).ok()).ok_or_else(error_signature)?;
    key.verify_strict(bytes, &signature).map_err(|_| error_signature())
}

#[cfg(windows)]
use aster_platform_windows::installer::CONSOLE_FILES;

#[cfg(windows)]
fn package_files(archive: &[u8]) -> Result<[Vec<u8>; 3], String> {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(io::Cursor::new(archive)).map_err(|e| e.to_string())?;
    let names = [BINARY, CONSOLE_FILES[0], CONSOLE_FILES[1]];
    let mut candidates = names.map(|_| Vec::new());
    for index in 0..zip.len() {
        let Ok(meta) = zip.by_index_data(index) else { continue };
        if !meta.is_file() { continue; }
        let Ok(path) = meta.name() else { continue };
        let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
        if let Some(slot) = names.iter().position(|&expected| expected == name) { candidates[slot].push(index); }
    }
    let mut extract = |slot: usize| {
        for &index in &candidates[slot] {
            let Ok(mut file) = zip.by_index(index) else { continue };
            let mut bytes = Vec::with_capacity(file.size() as usize);
            file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            return Ok(bytes);
        }
        Err(error_missing(names[slot]))
    };
    Ok([extract(0)?, extract(1)?, extract(2)?])
}

#[cfg(not(windows))]
pub fn binary(archive: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for entry in tar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        let top_level = path.components().filter(|c| matches!(c, std::path::Component::Normal(_))).count() <= 2;
        if top_level && path.file_name().is_some_and(|f| f == BINARY) && entry.header().entry_type().is_file() {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            return Ok(bytes);
        }
    }
    Err(error_missing(BINARY))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(suffix);
    path.with_file_name(name)
}

pub(crate) fn old_name(live: &Path, k: usize) -> PathBuf {
    with_suffix(live, &if k == 0 { ".old".to_owned() } else { format!(".old{k}") })
}

fn installation_files(exe: &Path) -> Vec<PathBuf> {
    let paths = std::iter::once(exe.to_owned());
    #[cfg(windows)]
    let paths = paths.chain(CONSOLE_FILES.map(|name| exe.with_file_name(name)));
    paths.collect()
}

fn old_files(exe: &Path) -> Vec<PathBuf> {
    installation_files(exe).into_iter().flat_map(|path| (0..=OLD_SLOTS).map(move |k| old_name(&path, k))).collect()
}

fn installation(exe: &Path) -> io::Result<Installation> {
    Installation::begin(exe.parent().unwrap_or(Path::new(".")), &installation_files(exe))
}

pub fn remove_old(exe: &Path) {
    let lock = match installation(exe) {
        Ok(lock) => lock,
        Err(error) => {
            tracing::warn!("update cleanup skipped for {}: {error}", exe.display());
            return;
        }
    };
    for old in old_files(exe) {
        let _ = fs::remove_file(old);
    }
    if let Err(error) = lock.remove_abandoned() { tracing::warn!("update folders not checked for {}: {error}", exe.display()); }
}

pub fn writable(dir: &Path) -> bool {
    let probe = dir.join(PROBE);
    let Ok(file) = fs::OpenOptions::new().write(true).create_new(true).open(&probe) else { return false };
    drop(file);
    fs::remove_file(probe).is_ok()
}

pub type Elevate<'a> = &'a mut dyn FnMut(&[u8], &str) -> Result<bool, String>;

fn unpack(archive: &[u8], exe: &Path) -> Result<(), String> {
    let dir = exe.parent().unwrap_or(Path::new("."));
    let name = exe.file_name().map_or_else(|| BINARY.to_owned(), |n| n.to_string_lossy().into_owned());
    #[cfg(windows)]
    let [executable, api, host] = package_files(archive)?;
    #[cfg(windows)]
    let files = [
        (CONSOLE_FILES[0].to_owned(), api),
        (CONSOLE_FILES[1].to_owned(), host),
        (name, executable),
    ];
    #[cfg(not(windows))]
    let files = [(name, binary(archive)?)];
    swap(dir, &files)
}

pub fn install(release: &Release, exe: &Path, public_key: &str, download: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>, installing: &mut dyn FnMut() -> Result<(), String>, elevate: Option<Elevate>) -> Result<(), Failure> {
    let can_write = writable(exe.parent().unwrap_or(Path::new(".")));
    install_into(release, exe, public_key, download, installing, elevate, can_write)
}

pub fn install_into(release: &Release, exe: &Path, public_key: &str, download: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>, installing: &mut dyn FnMut() -> Result<(), String>, elevate: Option<Elevate>, can_write: bool) -> Result<(), Failure> {
    let dir = exe.parent().unwrap_or(Path::new("."));
    let read_only = || Failure::ReadOnly(dir.display().to_string());
    let elevate = match (can_write, elevate) {
        (true, _) => None,
        (false, Some(e)) if dir.is_dir() => Some(e),
        (false, _) => return Err(read_only()),
    };
    let signature = authenticate(&release.signature, public_key, Some(release)).map_err(Failure::Failed)?;
    let archive = download(&release.url).map_err(Failure::Failed)?;
    verify(&archive, &signature, public_key).map_err(Failure::Failed)?;
    installing().map_err(Failure::Failed)?;
    match elevate {
        None => unpack(&archive, exe).map_err(Failure::Failed),
        Some(e) => match e(&archive, &release.signature) {
            Ok(true) => Ok(()),
            Ok(false) => Err(read_only()),
            Err(e) => Err(Failure::Failed(e)),
        },
    }
}

pub fn install_elevated(archive: &Path, signature: &str, public_key: &str, exe: &Path, delete_at_reboot: &mut dyn FnMut(&Path)) -> Result<(), String> {
    let signature = authenticate(signature, public_key, None)?;
    let bytes = read_local(archive, MAX_ARCHIVE, &mut |_, _| true).map_err(download_error)?;
    verify(&bytes, &signature, public_key)?;
    unpack(&bytes, exe)?;
    let Ok(_lock) = installation(exe) else { return Ok(()) };
    for old in old_files(exe) {
        if fs::remove_file(&old).is_err() && fs::symlink_metadata(&old).is_ok() {
            delete_at_reboot(&old);
        }
    }
    Ok(())
}

#[cfg(windows)]
pub fn setup_lock(exe: &Path) -> io::Result<Box<dyn Send>> {
    Ok(Box::new(installation(exe)?))
}

pub fn install_from_command_line<P: Platform>(archive: Option<&String>, signature: Option<&String>) -> i32 {
    let (Some(archive), Some(signature)) = (archive.map(PathBuf::from), signature) else { return 2 };
    let result = running_exe().and_then(|exe| install_elevated(&archive, signature, PUBLIC_KEY, &exe, &mut |p| P::delete_at_reboot(p)));
    match result {
        Ok(()) => 0,
        Err(e) => {
            let _ = exclusive(&error_file(&archive), e.as_bytes());
            1
        }
    }
}

fn error_file(archive: &Path) -> PathBuf {
    with_suffix(archive, ".error")
}

fn elevated<P: Platform>(archive: &[u8], signature: &str) -> Result<bool, String> {
    let file = unique(&std::env::temp_dir(), ".zip").map_err(|e| e.to_string())?;
    let handle = exclusive(&file, archive).map_err(|e| format!("{}: {e}", file.display()))?;
    let ran = P::run_elevated(&[INSTALL_ELEVATED.to_owned(), file.to_string_lossy().into_owned(), signature.to_owned()]);
    drop(handle);
    let reason = fs::symlink_metadata(error_file(&file)).ok().filter(|m| m.is_file() && m.len() <= 65536)
        .and_then(|_| fs::read_to_string(error_file(&file)).ok());
    let _ = fs::remove_file(&file);
    let _ = fs::remove_file(error_file(&file));
    match ran {
        Ok(0) => Ok(true),
        Ok(code) => Err(reason.unwrap_or_else(|| aster_core::i18n::app_error(&format!("the installer stopped with code {code}")))),
        Err(e) if e.code == CANCELLED => Ok(false),
        Err(e) => Err(e.localized()),
    }
}

fn local_into(path: &Path, body: &mut aster_platform::http::Body, progress: &mut dyn FnMut(u64, Option<u64>) -> bool) -> Result<(), PlatformError> {
    use std::io::Read;
    let failed = |e| PlatformError::new(-1, format!("{}: {e}", path.display()));
    let mut file = fs::File::open(path).map_err(failed)?;
    let total = file.metadata().ok().map(|m| m.len());
    body.receive(progress, |out, report| {
        let mut download = aster_platform::http::Download::begin(out, report, total)?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = file.read(&mut buf).map_err(failed)?;
            if n == 0 { return download.finish(total); }
            download.chunk(&buf[..n], total)?;
        }
    })
}

fn read_local(path: &Path, limit: u64, progress: &mut dyn FnMut(u64, Option<u64>) -> bool) -> Result<Vec<u8>, PlatformError> {
    let mut body = aster_platform::http::Body::new(limit);
    local_into(path, &mut body, progress)?;
    Ok(body.into_bytes())
}

fn fetch<P: Platform>(url: &str, limit: u64, progress: &mut dyn FnMut(u64, Option<u64>) -> bool) -> Result<Vec<u8>, PlatformError> {
    if let Some(path) = local_path(url) { return read_local(Path::new(path), limit, progress); }
    let mut body = aster_platform::http::Body::new(limit);
    body.receive(progress, |out, report| P::download(url, out, report))?;
    Ok(body.into_bytes())
}

fn download_error(error: PlatformError) -> String {
    if error.code == aster_platform::http::CANCELLED { error_cancelled() } else { error.localized() }
}

fn manifest_result(result: Result<Vec<u8>, PlatformError>) -> Result<Option<Vec<u8>>, String> {
    match result {
        Err(error) if error.code == 404 => Ok(None),
        other => other.map(Some).map_err(download_error),
    }
}

fn check<P: Platform>() -> Result<Option<Release>, String> {
    let (manifest, local) = match std::env::var_os(LOCAL_MANIFEST) {
        Some(path) => (read_local(Path::new(&path), MAX_DESCRIPTION, &mut |_, _| true).map_err(download_error)?, true),
        None if !network_allowed() => return Err(error_off()),
        None => match manifest_result(fetch::<P>(MANIFEST_URL, MAX_DESCRIPTION, &mut |_, _| true))? {
            None => return Ok(None),
            Some(bytes) => (bytes, false),
        },
    };
    decide(&manifest, PLATFORM, CURRENT, local)
}

pub fn running_exe() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(fs::canonicalize(&exe).unwrap_or(exe))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub owner: WindowId,
    job: u64,
}

#[derive(Clone, Copy)]
pub enum Restart {
    Settings(WindowId),
    Installed(Target),
}

impl Restart {
    pub fn owner(self) -> WindowId {
        match self { Self::Settings(id) => id, Self::Installed(target) => target.owner }
    }
}

type Job = (Target, UpdateRequest, Arc<AtomicBool>);
type Response = (Target, Reply);

fn run<P: Platform>(jobs: Receiver<Job>, tx: Sender<Response>, wake: Wake, publication: Arc<Publication>, public_key: &str, exe: impl Fn() -> Result<PathBuf, String>) {
    for (target, job, cancel) in jobs {
        if publication.stopped.load(Ordering::Acquire) { break; }
        let send = |r: Reply| {
            let _ = tx.send((target, r));
            wake();
        };
        let release = match job {
            UpdateRequest::Install(release) => release,
            UpdateRequest::Check { manual } => {
                send(Reply::Ui(UpdateEvent::Checked { manual, found: check::<P>() }));
                continue;
            }
            UpdateRequest::Cancel => continue,
        };
        if cancel.load(Ordering::Acquire) {
            send(Reply::Ui(UpdateEvent::Failed(error_cancelled())));
            continue;
        }
        let mut shown = None;
        let mut download = |url: &str| {
            if !is_local(url) && !network_allowed() {
                return Err(error_off());
            }
            fetch::<P>(url, MAX_ARCHIVE, &mut |received, total| {
                let step = percent(received, total).map_or(received >> 20, u64::from);
                if shown != Some(step) {
                    shown = Some(step);
                    send(Reply::Ui(UpdateEvent::Progress { received, total }));
                }
                !cancel.load(Ordering::Acquire) && !publication.stopped.load(Ordering::Acquire)
            })
            .map_err(|e| if cancel.load(Ordering::Acquire) { error_cancelled() } else { download_error(e) })
        };
        let mut permit = None;
        let result = match exe() {
            Ok(exe) => {
                let mut elevate = elevated::<P>;
                install(&release, &exe, public_key, &mut download, &mut || {
                    permit = Some(publication.admit(&cancel)?);
                    send(Reply::Ui(UpdateEvent::Installing));
                    Ok(())
                }, cfg!(windows).then_some(&mut elevate as Elevate)).map(|()| exe)
            }
            Err(e) => Err(Failure::Failed(e)),
        };
        drop(permit);
        match result {
            Ok(exe) => {
                if let Err(error) = P::update_install_registration(&exe, &release.version) {
                    tracing::warn!("could not refresh Windows installation registration: {error}");
                }
                tracing::info!("installed Aster {} into {}, restarting", release.version, exe.display());
                send(Reply::Restart(exe, Arc::new(release)));
            }
            Err(Failure::ReadOnly(dir)) => send(Reply::Ui(UpdateEvent::ReadOnly(dir))),
            Err(Failure::Failed(e)) => {
                tracing::warn!("cannot install Aster {}: {e}", release.version);
                send(Reply::Ui(UpdateEvent::Failed(e)));
            }
        }
    }
}

pub fn deliver(owner: WindowId, id: WindowId, app: &mut aster_core::app::App, event: UpdateEvent) -> Option<aster_core::notifications::Notification> {
    use aster_core::notifications::Notification;
    use aster_core::i18n::t;
    if id == owner {
        app.on_update(event);
        None
    } else {
        let check = matches!(event, UpdateEvent::Checked { .. });
        let message = match event {
            UpdateEvent::Checked { found: Ok(Some(release)), .. } =>
                aster_core::i18n::tf("Aster {version} is available", &[("version", &release.version)]),
            UpdateEvent::Checked { manual: true, found: Ok(None) } =>
                aster_core::i18n::tf("Aster {version} is up to date", &[("version", CURRENT)]),
            UpdateEvent::Checked { manual: true, found: Err(error) } =>
                aster_core::i18n::tf("Could not check for updates: {error}", &[("error", &error)]),
            UpdateEvent::Failed(error) => error,
            UpdateEvent::ReadOnly(dir) => aster_core::i18n::tf("Aster cannot replace its files in {dir}. Download the new version from the release page.", &[("dir", &dir)]),
            _ => return None,
        };
        if !check {
            app.extension_action(aster_core::extensions::Action::Notify(message));
            return None;
        }
        Some(Notification { target: app.window_notification_target(), withdrawn: None, title: t("Check for updates").into(), body: message, action: t("Open").into() })
    }
}

#[derive(Default)]
pub struct Publication {
    stopped: AtomicBool,
    active: std::sync::Mutex<Option<Receiver<()>>>,
}

impl Publication {
    pub fn begin(&self) -> Option<Sender<()>> {
        let mut active = self.active.lock().unwrap();
        if self.stopped.load(Ordering::Acquire) { return None; }
        let (done, wait) = crossbeam_channel::bounded(0);
        *active = Some(wait);
        Some(done)
    }

    fn admit(&self, cancel: &AtomicBool) -> Result<Sender<()>, String> {
        if cancel.load(Ordering::Acquire) { return Err(error_cancelled()); }
        self.begin().ok_or_else(error_cancelled)
    }

    pub fn close(&self) -> Option<Receiver<()>> {
        self.stopped.store(true, Ordering::Release);
        self.active.lock().unwrap().take()
    }
}

pub struct UpdateWorker {
    jobs: Sender<Job>,
    events: Receiver<Response>,
    next: u64,
    installed: Option<(Target, Arc<Release>, PathBuf)>,
    installs: std::collections::HashMap<WindowId, (u64, Arc<AtomicBool>)>,
}

impl UpdateWorker {
    fn new(jobs: Sender<Job>, events: Receiver<Response>) -> Self {
        Self { jobs, events, next: 0, installed: None, installs: Default::default() }
    }

    pub fn start<P: Platform>(wake: Wake, publication: Arc<Publication>) -> io::Result<Self> {
        let (jobs, rx) = unbounded();
        let (tx, events) = unbounded();
        std::thread::Builder::new().name("aster-update".into()).spawn(move || run::<P>(rx, tx, wake, publication, PUBLIC_KEY, running_exe))?;
        Ok(Self::new(jobs, events))
    }

    pub fn submit(&mut self, owner: WindowId, request: UpdateRequest) -> bool {
        if request == UpdateRequest::Cancel {
            if let Some((_, cancel)) = self.installs.get(&owner) {
                cancel.store(true, Ordering::Release);
            }
            return true;
        }
        let target = Target { owner, job: self.next };
        self.next += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        let install = matches!(request, UpdateRequest::Install(_));
        if self.jobs.send((target, request, cancel.clone())).is_err() { return false; }
        if install { self.installs.insert(owner, (target.job, cancel)); }
        true
    }

    pub fn retry(&mut self, owner: WindowId, request: &UpdateRequest) -> Option<(Restart, PathBuf)> {
        let UpdateRequest::Install(release) = request else { return None };
        let (target, installed, exe) = self.installed.as_mut()?;
        if installed.as_ref() != release { return None; }
        *target = Target { owner, job: self.next };
        self.next += 1;
        Some((Restart::Installed(*target), exe.clone()))
    }

    pub fn restart_failed(&self, cause: Restart, window: WindowId, app: &mut aster_core::app::App, error: &str) {
        if let Restart::Installed(target) = cause {
            if window == target.owner && !self.installs.contains_key(&window) &&
                self.installed.as_ref().is_some_and(|(current, _, _)| *current == target) {
                app.on_update(UpdateEvent::Failed(error.to_owned()));
                return;
            }
        }
        app.restart_failed(error);
    }

    pub fn receive(&mut self) -> Option<(Target, Reply)> {
        while let Ok((target, reply)) = self.events.try_recv() {
            if !matches!(reply, Reply::Ui(UpdateEvent::Checked { .. })) {
                let current = self.installs.get(&target.owner).is_some_and(|(id, _)| *id == target.job);
                if !current && !matches!(reply, Reply::Restart(..)) { continue; }
                if current && !matches!(reply, Reply::Ui(UpdateEvent::Progress { .. } | UpdateEvent::Installing)) {
                    self.installs.remove(&target.owner);
                }
            }
            if let Reply::Restart(exe, release) = &reply {
                self.installed = Some((target, release.clone(), exe.clone()));
            }
            return Some((target, reply));
        }
        None
    }
}

pub fn on_start<P: Platform>() {
    if let Some(pid) = std::env::var_os(RESTARTED_FROM) {
        std::env::remove_var(RESTARTED_FROM);
        if let Some(pid) = pid.to_str().and_then(|p| p.parse().ok()) {
            P::wait_exit(pid, EXIT_WAIT);
        }
        RESTARTED.store(true, Ordering::Release);
    }
    if let Ok(exe) = running_exe() {
        remove_old(&exe);
    }
}

pub fn restarted() -> bool {
    RESTARTED.load(Ordering::Acquire)
}

pub fn schedule_relaunch(exe: PathBuf) {
    let _ = RELAUNCH.set(exe);
}

pub fn relaunch_if_requested<P: Platform>() {
    let Some(exe) = RELAUNCH.get() else { return };
    let mut command = std::process::Command::new(exe);
    P::prepare_relaunch(&mut command);
    if let Err(e) = aster_platform::spawn_lock::spawn(command.env(RESTARTED_FROM, std::process::id().to_string())) {
        tracing::error!("cannot restart Aster {}: {e}", exe.display());
    }
}

#[cfg(test)]
#[path = "../test/update.rs"]
mod tests;
