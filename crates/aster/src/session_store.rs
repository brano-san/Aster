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

pub fn parse_startup(text: &str, restore: bool, closed: bool) -> Option<SessionState> {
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
        if self.tx.send(Task::Barrier(ready, resume)).is_err() { return false; }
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
    state.resolve_folders();
    persist(path, state)
}

pub fn persist(path: &Path, state: &SessionState) -> io::Result<()> {
    aster_platform::atomic_file::write::<crate::Native>(path, state.to_text().as_bytes())
}

#[cfg(test)]
#[path = "../test/session_store.rs"]
mod tests;
