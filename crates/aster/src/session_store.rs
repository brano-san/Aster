use crate::local_spawn::LocalSpawns;
use aster_core::session::SessionState;
use crossbeam_channel::{bounded, unbounded, Receiver, RecvTimeoutError, Sender};
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Recent {
    recent: Vec<String>,
    recent_folders: Vec<String>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct ClosedWindow {
    closed: Vec<aster_core::session::TabState>,
    workspaces: Vec<ClosedWorkspace>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct ClosedWorkspace {
    closed: Vec<aster_core::session::TabState>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Closed {
    recent: Vec<String>,
    recent_folders: Vec<String>,
    windows: Vec<ClosedWindow>,
}

fn closed_tabs(tabs: impl Iterator<Item = aster_core::session::TabState>) -> Vec<aster_core::session::WindowState> {
    let mut closed: Vec<_> = tabs.collect();
    closed.drain(..closed.len().saturating_sub(10));
    if closed.is_empty() { Vec::new() } else { vec![aster_core::session::WindowState { closed, ..Default::default() }] }
}

pub fn closed_only(windows: Vec<aster_core::session::WindowState>) -> Vec<aster_core::session::WindowState> {
    collect_history(windows.into_iter().map(|window| ClosedWindow {
        closed: window.closed,
        workspaces: window.workspaces.into_iter().map(|workspace| ClosedWorkspace { closed: workspace.closed }).collect(),
    }))
}

fn collect_history(windows: impl Iterator<Item = ClosedWindow>) -> Vec<aster_core::session::WindowState> {
    let mut active = Vec::new();
    let mut background = Vec::new();
    for window in windows {
        active.extend(window.closed);
        for workspace in window.workspaces { background.extend(workspace.closed); }
    }
    closed_tabs(background.into_iter().chain(active))
}

#[derive(Default)]
pub struct Retired(Vec<aster_core::session::TabState>);

impl Retired {
    pub fn retain(&mut self, snapshot: aster_core::session::WindowState) {
        if snapshot.has_layout() { return; }
        self.0.extend(snapshot.closed);
        self.0.drain(..self.0.len().saturating_sub(10));
    }

    pub fn snapshot(&self) -> Option<aster_core::session::WindowState> {
        (!self.0.is_empty()).then(|| aster_core::session::WindowState { closed: self.0.clone(), ..Default::default() })
    }
}

pub fn saved_windows(windows: impl Iterator<Item = aster_core::session::WindowState>, history: bool) -> Vec<aster_core::session::WindowState> {
    let mut closed = Vec::new();
    let mut live: Vec<_> = windows.filter_map(|mut window| {
        if !history {
            window.closed.clear();
            for workspace in &mut window.workspaces { workspace.closed.clear(); }
        }
        if window.has_layout() { return Some(window); }
        if history { closed.extend(window.closed); }
        None
    }).collect();
    if let Some(first) = live.first_mut() {
        first.closed.extend(closed);
        first.closed.drain(..first.closed.len().saturating_sub(10));
        live
    } else {
        closed_tabs(closed.into_iter())
    }
}

#[derive(Clone)]
pub enum Destination {
    Primary(std::path::PathBuf),
    Recovery(std::path::PathBuf),
    Unowned,
}

impl Destination {
    pub fn path(&self) -> Option<&Path> {
        match self { Self::Primary(path) | Self::Recovery(path) => Some(path), Self::Unowned => None }
    }

    pub fn warning(&self) -> Option<String> {
        match self {
            Self::Primary(_) => None,
            Self::Recovery(path) => Some(aster_core::session::recovery_warning(&path.file_name()?.to_string_lossy())),
            Self::Unowned => Some(aster_core::session::unsaved_warning(crate::safe_mode()).into()),
        }
    }

    pub fn restart_path(&self) -> Option<&Path> {
        match self { Self::Primary(path) => Some(path), Self::Recovery(_) | Self::Unowned => None }
    }
}

fn claim(path: &Path, mut pause: impl FnMut(Duration)) -> io::Result<Option<std::fs::File>> {
    #[cfg(windows)]
    use aster_platform_windows::config_lock::try_lock;
    #[cfg(target_os = "linux")]
    use aster_platform_linux::config_lock::try_lock;
    let lock = path.with_extension("lock");
    for _ in 0..20 {
        if let Some(owner) = try_lock(&lock)? { return Ok(Some(owner)); }
        pause(Duration::from_millis(10));
    }
    try_lock(&lock)
}

pub fn open(path: std::path::PathBuf, restore: bool, closed: bool) -> (Destination, SessionState) {
    static OWNER: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();
    match claim(&path, std::thread::sleep) {
        Ok(Some(owner)) => { let _ = OWNER.set(owner); }
        Ok(None) => return (Destination::Unowned, SessionState::default()),
        Err(error) => tracing::warn!("session owner not checked: {error}"),
    }
    load(path, restore, closed, |path| std::fs::read_to_string(path))
}

fn load(path: std::path::PathBuf, restore: bool, closed: bool, read: impl FnOnce(&Path) -> io::Result<String>) -> (Destination, SessionState) {
    let result = match read(&path) {
        Ok(text) => parse_startup(&text, restore, closed).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(SessionState::default()),
        Err(error) => Err(error),
    };
    match result {
        Ok(state) => (Destination::Primary(path), state),
        Err(error) => {
            let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
            let recovery = path.with_file_name(format!("session-recovery-{time:x}.json"));
            tracing::warn!("cannot load {}: {error}, saving separately to {}", path.display(), recovery.display());
            (Destination::Recovery(recovery), SessionState::default())
        }
    }
}

pub fn parse_startup(text: &str, restore: bool, closed: bool) -> Option<SessionState> {
    #[derive(serde::Deserialize)]
    struct Format { version: Option<u32> }
    if serde_json::from_str::<Format>(text).ok()?.version.is_some_and(|version| version != 1) { return None; }
    if restore {
        let mut state = SessionState::parse(text)?;
        state.windows = saved_windows(state.windows.into_iter(), closed);
        return Some(state);
    }
    if closed {
        let saved: Closed = serde_json::from_str(text).ok()?;
        let windows = collect_history(saved.windows.into_iter());
        return Some(SessionState { windows, recent: saved.recent, recent_folders: saved.recent_folders });
    }
    let saved: Recent = serde_json::from_str(text).ok()?;
    Some(SessionState { recent: saved.recent, recent_folders: saved.recent_folders, ..Default::default() })
}

type Snapshot = (u64, Arc<SessionState>);
type Slot = Arc<Mutex<Option<Snapshot>>>;

enum Task {
    Write(Slot),
    Barrier(Sender<()>, Receiver<()>),
}

#[derive(Default)]
pub struct Schedule {
    next: Option<Instant>,
    pending: bool,
}

impl Schedule {
    pub fn request(&mut self) { self.pending = true; }

    pub fn due(&mut self, now: Instant) -> bool {
        if !self.pending || self.next.is_some_and(|next| now < next) { return false; }
        self.pending = false;
        self.next = Some(now + Duration::from_millis(100));
        true
    }

    pub fn deadline(&self) -> Option<Instant> { self.next.filter(|_| self.pending) }
}

pub struct Store {
    tx: Sender<Task>,
    waiting: Slot,
    latest: Option<Arc<SessionState>>,
    revision: u64,
    barrier: u64,
    pending: bool,
    reported: bool,
}

impl Store {
    pub fn start(write: impl Fn(&SessionState) -> io::Result<()> + Send + 'static, reply: impl Fn(u64, Option<String>) + Send + 'static) -> io::Result<Self> {
        let (tx, rx) = unbounded();
        std::thread::Builder::new().name("aster-checkpoint".into()).spawn(move || {
            save_loop(rx, write, reply, Duration::from_secs(1));
        })?;
        Ok(Self::new(tx))
    }

    fn new(tx: Sender<Task>) -> Self {
        Self { tx, waiting: Slot::default(), latest: None, revision: 0, barrier: 0, pending: false, reported: false }
    }

    pub fn checkpoint(&mut self, state: SessionState) -> bool {
        if self.latest.as_deref() == Some(&state) { return true; }
        let state = Arc::new(state);
        self.revision += 1;
        let mut slot = self.waiting.lock().unwrap();
        let wake = slot.replace((self.revision, state.clone())).is_none();
        if wake && self.tx.send(Task::Write(self.waiting.clone())).is_err() {
            *slot = None;
            return false;
        }
        self.latest = Some(state);
        self.pending = true;
        true
    }

    pub fn confirm(&mut self, revision: u64, error: Option<String>) -> Option<String> {
        if !self.pending || revision <= self.barrier || revision > self.revision { return None; }
        if revision == self.revision { self.pending = error.is_some(); }
        let show = !self.reported;
        self.reported = error.is_some();
        error.filter(|_| show)
    }

    pub fn full(&mut self, jobs: &LocalSpawns, save: impl FnOnce() + Send + 'static) -> bool {
        self.barrier = self.revision;
        self.latest = None;
        self.waiting = Slot::default();
        self.pending = false;
        self.reported = false;
        let (ready, wait) = bounded(1);
        let (done, resume) = bounded::<()>(0);
        if self.tx.send(Task::Barrier(ready, resume)).is_err() { tracing::warn!("checkpoint worker stopped"); }
        jobs.enqueue_save(move || {
            let _ = wait.recv();
            save();
            drop(done);
        })
    }
}

fn save_loop(rx: Receiver<Task>, write: impl Fn(&SessionState) -> io::Result<()>, reply: impl Fn(u64, Option<String>), initial: Duration) {
    let mut delay = initial;
    let mut retry = None;
    let mut next = Instant::now();
    loop {
        let task = if retry.is_some() {
            match rx.recv_deadline(next) {
                Ok(task) => Some(task),
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => None,
            }
        } else {
            let Ok(task) = rx.recv() else { return };
            Some(task)
        };
        match task {
            Some(Task::Barrier(ready, resume)) => {
                retry = None;
                delay = initial;
                let _ = ready.send(());
                let _ = resume.recv();
                next = Instant::now();
                continue;
            }
            Some(Task::Write(slot)) => {
                retry = slot.lock().unwrap().take();
                if Instant::now() < next { continue; }
            }
            None => {}
        }
        let Some((revision, state)) = retry.take() else { continue };
        let error = write(&state).err();
        if error.is_some() {
            retry = Some((revision, state));
            next = Instant::now() + delay;
            delay = (delay * 2).min(Duration::from_secs(30));
        } else {
            delay = initial;
        }
        reply(revision, error.map(|e| e.to_string()));
    }
}

pub fn restart(result: io::Result<()>, exe: std::path::PathBuf) -> Result<std::path::PathBuf, String> {
    result.map(|()| exe).map_err(|error| error.to_string())
}

pub fn save(path: &Path, state: &mut SessionState) -> io::Result<()> {
    save_with(state, |bytes| aster_platform::atomic_file::write::<crate::Native>(path, bytes), std::thread::sleep)
}

fn save_with(state: &mut SessionState, mut write: impl FnMut(&[u8]) -> io::Result<()>, pause: impl FnMut(Duration)) -> io::Result<()> {
    state.resolve_folders();
    let text = encode(state)?;
    retry_final(|| write(text.as_bytes()), pause)
}

fn retry_final(mut write: impl FnMut() -> io::Result<()>, mut pause: impl FnMut(Duration)) -> io::Result<()> {
    for delay in [20, 80, 200] {
        match write() {
            Err(error) if temporary(&error) => pause(Duration::from_millis(delay)),
            result => return result,
        }
    }
    write()
}

fn temporary(error: &io::Error) -> bool {
    #[cfg(windows)]
    if matches!(error.raw_os_error(), Some(5 | 32 | 33)) { return true; }
    matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        | io::ErrorKind::ResourceBusy | io::ErrorKind::ExecutableFileBusy)
}

fn encode(state: &SessionState) -> io::Result<String> {
    let text = serde_json::to_string(state).map_err(io::Error::other)?;
    if SessionState::parse(&text).is_none() { return Err(io::ErrorKind::InvalidData.into()); }
    Ok(text)
}

pub fn persist(path: &Path, state: &SessionState) -> io::Result<()> {
    aster_platform::atomic_file::write::<crate::Native>(path, encode(state)?.as_bytes())
}

#[cfg(test)]
#[path = "../test/session_store.rs"]
mod tests;
