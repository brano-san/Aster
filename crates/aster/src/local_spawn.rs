use aster_core::app::Shared;
use aster_core::panes::PaneId;
use aster_core::profile::Stream;
use aster_core::session::WindowState;
use aster_platform::host::persistent::SessionInfo;
use aster_platform::{Platform, PlatformError, Pty, SpawnRequest, Spawned, WindowId};
use aster_vt::{Size, Terminal};
use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU8, Ordering}};
use std::time::{Duration, Instant};

type Key = (WindowId, PaneId);
type Job = Box<dyn FnOnce() + Send>;
const CANCELLED: u8 = 1;
const RESTARTING: u8 = 2;

pub struct Request {
    pub key: Key,
    pub request: SpawnRequest,
    pub terminal: Shared,
    pub delegation: Option<String>,
    pub stream: Option<Stream>,
    pub elevated: bool,
    pub clear: bool,
    pub hosted: bool,
    pub previous: Option<u64>,
    pub managed: Option<u64>,
    pub title: String,
    pub profile_id: Option<String>,
}

pub struct Ready {
    pub key: Key,
    pub terminal: Shared,
    pub clear: bool,
    pub replay: Option<(Terminal, (u16, u16))>,
    pub size: (u16, u16),
    pub notice: Option<String>,
    pub missing_folder: Option<String>,
    result: Option<Result<Spawned, PlatformError>>,
    cancelled: Arc<AtomicU8>,
    cleanup: Sender<Job>,
    closing: Arc<Closing>,
}

impl Ready {
    pub fn claim(&self, spawns: &mut LocalSpawns, owner: WindowId) -> Option<Pending> {
        spawns.take_matching((owner, self.key.1), &self.cancelled)
    }

    pub fn take(&mut self) -> Result<Spawned, PlatformError> {
        self.result.take().expect("local spawn result")
    }
}

impl Drop for Ready {
    fn drop(&mut self) {
        if let Some(Ok(spawned)) = self.result.take() {
            let closing = self.closing.clone();
            closing.used.store(true, Ordering::Relaxed);
            let resumed = self.replay.is_some();
            let restarting = self.cancelled.load(Ordering::Relaxed) == RESTARTING;
            if self.cleanup.send(Box::new(move || {
                let Spawned { pty, wait, .. } = spawned;
                let hosted = pty.host_session_id();
                if hosted.is_some() && resumed && restarting {
                    pty.detach();
                } else {
                    closing.kill(pty.into());
                }
                if hosted.is_none() { closing.wait(wait); }
            })).is_err() {
                tracing::error!("local cleanup worker stopped");
            }
        }
    }
}

struct PendingInput {
    origin: Option<PaneId>,
    input: crate::session::SessionInput,
}

#[derive(Default)]
pub struct Pending {
    resuming: bool,
    pub size: Option<(u16, u16)>,
    input: Vec<PendingInput>,
    cancelled: Arc<AtomicU8>,
}

impl Pending {
    pub fn push(&mut self, origin: Option<PaneId>, input: crate::session::SessionInput) {
        self.input.push(PendingInput { origin, input });
    }

    pub fn drain_input(&mut self) -> impl Iterator<Item = crate::session::SessionInput> + '_ {
        self.input.drain(..).map(|queued| queued.input)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let _ = self.cancelled.compare_exchange(0, CANCELLED, Ordering::Relaxed, Ordering::Relaxed);
    }
}

pub fn claim_host(app: &mut aster_core::app::App, owner: Option<PaneId>, host: u64) {
    for pane in app.restart_panes() {
        if owner != Some(pane) && app.pane_host_id(pane) == Some(host) {
            app.set_pane_host_id(pane, None);
        }
    }
    if let Some(pane) = owner { app.set_pane_host_id(pane, Some(host)); }
}

pub fn tracked(job: impl FnOnce() + Send + 'static) -> (impl FnOnce() + Send + 'static, std::sync::mpsc::Receiver<()>) {
    let (running, finished) = std::sync::mpsc::channel();
    (move || {
        job();
        drop(running);
    }, finished)
}

fn missing_folder(dir: Option<&std::path::Path>) -> Option<String> {
    dir.filter(|dir| !dir.is_dir()).map(|dir| dir.to_string_lossy().into_owned())
}

pub struct LocalSpawns {
    queue: Sender<Job>,
    cleanup: Sender<Job>,
    sender: Sender<Ready>,
    ready: Receiver<Ready>,
    pending: HashMap<Key, Pending>,
    claimed: HashMap<String, Receiver<Result<Spawned, PlatformError>>>,
    restore: Arc<Mutex<HashMap<u64, SessionInfo>>>,
    closing: Arc<Closing>,
}

type Wait = Box<dyn FnOnce() -> Option<u32> + Send>;

struct Closing {
    reap: Sender<Wait>,
    used: AtomicBool,
    sessions: Mutex<Vec<Arc<dyn Pty>>>,
}

impl Closing {
    fn wait(&self, wait: Wait) {
        if let Err(wait) = self.reap.send(wait) {
            tracing::error!("local reaper stopped");
            (wait.0)();
        }
    }

    fn kill(&self, pty: Arc<dyn Pty>) {
        pty.kill();
        if pty.host_session_id().is_some() {
            let mut active = self.sessions.lock().unwrap();
            active.retain(|pty| !pty.wait_host_close(Duration::ZERO));
            active.push(pty);
        }
    }
}

pub struct Worker {
    done: Receiver<()>,
    cleaned: Receiver<()>,
    reaped: Receiver<()>,
    closing: Arc<Closing>,
}

impl Worker {
    pub fn finish(self) {
        if !self.closing.used.load(Ordering::Relaxed) { return; }
        let deadline = Instant::now() + Duration::from_secs(8);
        if self.done.recv_deadline(deadline).is_err() {
            tracing::warn!("local spawn worker did not finish before exit");
        }
        if self.cleaned.recv_deadline(deadline).is_err() {
            tracing::warn!("local cleanup worker did not finish before exit");
        }
        let sessions = std::mem::take(&mut *self.closing.sessions.lock().unwrap());
        drop(self.closing);
        if self.reaped.recv_deadline(deadline).is_err() {
            tracing::warn!("local reaper did not finish before exit");
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        for pty in sessions {
            if !pty.wait_host_close(deadline.saturating_duration_since(Instant::now())) {
                tracing::warn!("persistent terminal host did not confirm shell closure before exit");
            }
        }
    }
}

impl LocalSpawns {
    pub fn new() -> io::Result<(Self, Worker)> {
        let (queue, tasks) = unbounded::<Job>();
        let (sender, ready) = unbounded();
        let (finished, done) = bounded(1);
        let (reap, waits) = unbounded::<Wait>();
        let (ended, reaped) = bounded(1);
        std::thread::Builder::new().name("aster-local-reap".into()).spawn(move || {
            for wait in waits { wait(); }
            let _ = ended.send(());
        })?;
        let closing = Arc::new(Closing { reap, used: AtomicBool::new(false), sessions: Mutex::default() });
        std::thread::Builder::new().name("aster-local-spawn".into()).spawn(move || {
            for job in tasks {
                job();
            }
            let _ = finished.send(());
        })?;
        let (cleanup, jobs) = unbounded::<Job>();
        let (stopped, cleaned) = bounded(1);
        std::thread::Builder::new().name("aster-local-cleanup".into()).spawn(move || {
            for job in jobs { job(); }
            let _ = stopped.send(());
        })?;
        let worker = Worker { done, cleaned, reaped, closing: closing.clone() };
        Ok((Self { queue, cleanup, sender, ready, pending: HashMap::new(), claimed: HashMap::new(), restore: Arc::default(), closing }, worker))
    }

    pub fn claim_delegation<P: Platform>(&mut self, token: &str) -> io::Result<()> {
        if self.claimed.contains_key(token) { return Ok(()); }
        let (send, receive) = bounded(1);
        let owned_token = token.to_owned();
        std::thread::Builder::new().name("aster-console-claim".into()).spawn(move || {
            let _ = send.send(P::attach_delegated_console(&owned_token));
        })?;
        self.claimed.insert(token.to_owned(), receive);
        Ok(())
    }

    pub fn prepare_restore<P: Platform>(&self, windows: &[WindowState]) {
        let ids = crate::pty_host::restore_ids(windows);
        if ids.iter().all(Option::is_none) { return; }
        let restore = self.restore.clone();
        let _ = self.queue.send(Box::new(move || {
            match crate::pty_host::restore::<P>(&ids) {
                Ok(list) => *restore.lock().unwrap() = list,
                Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {}
                Err(error) => tracing::warn!("could not list persistent terminal sessions: {error}"),
            }
        }));
    }

    pub fn kill_detached<P: Platform>(&self, id: u64) {
        self.closing.used.store(true, Ordering::Relaxed);
        let _ = self.queue.send(Box::new(move || crate::pty_host::kill_detached::<P>(id)));
    }

    pub fn folder_queue(&self, probe: impl Fn(u32) -> Option<String> + Clone + Send + Sync + 'static, wake: aster_core::app::Wake) -> aster_core::folders::Queue {
        let queue = self.queue.clone();
        Arc::new(move |work| {
            let ready = wake.clone();
            let probe = probe.clone();
            if queue.send(Box::new(move || {
                work.run(probe);
                ready();
            })).is_err() {
                tracing::error!("folder worker stopped");
                wake();
            }
        })
    }

    pub fn enqueue_save(&self, save: impl FnOnce() + Send + 'static) -> bool {
        self.closing.used.store(true, Ordering::Relaxed);
        let (ready, folders) = bounded(1);
        let _ = self.queue.send(Box::new(move || { let _ = ready.send(()); }));
        let job: Job = Box::new(move || {
            let _ = folders.recv_timeout(Duration::from_millis(200));
            save();
        });
        let Err(failed) = self.cleanup.send(job) else { return true };
        let queued = self.queue.send(failed.0).is_ok();
        if !queued { tracing::error!("session save workers stopped"); }
        queued
    }

    pub fn rollback(&self, spawned: Spawned, reattached: bool) {
        let closing = self.closing.clone();
        closing.used.store(true, Ordering::Relaxed);
        let job: Job = Box::new(move || {
            let Spawned { pty, reader, writer, raw, wait } = spawned;
            let hosted = pty.host_session_id().is_some();
            if reattached && hosted { pty.detach(); } else { closing.kill(pty.into()); }
            drop((reader, writer, raw));
            if !hosted { closing.wait(wait); }
        });
        if let Err(failed) = self.cleanup.send(job) {
            if self.queue.send(failed.0).is_err() { tracing::error!("local cleanup workers unavailable"); }
        }
    }

    pub fn stop(&self, session: crate::session::Session, detach: bool) {
        session.close_input();
        let closing = self.closing.clone();
        closing.used.store(true, Ordering::Relaxed);
        let job: Job = Box::new(move || {
            session.abandon_transfer();
            if detach && session.pty.host_session_id().is_some() { session.pty.detach(); }
            else { closing.kill(session.pty); }
        });
        if let Err(failed) = self.cleanup.send(job) {
            if self.queue.send(failed.0).is_err() { tracing::error!("local stop workers unavailable"); }
        }
    }

    pub fn launch<P: Platform>(&mut self, request: Request, wake: impl FnOnce() + Send + 'static) -> io::Result<()> {
        let Request { key, request, terminal, delegation, stream, elevated, clear, hosted, previous, title, profile_id, managed } = request;
        let elevated = elevated && managed.is_none();
        let claimed = delegation.as_ref().and_then(|token| self.claimed.remove(token));
        let worker_name = if delegation.is_some() { Some("aster-console-attach") } else if elevated { Some("aster-elevate") } else { None };
        let mut pending = Pending::default();
        pending.resuming = managed.is_some() || hosted && previous.is_some();
        let cancelled = pending.cancelled.clone();
        let sender = self.sender.clone();
        let restore = self.restore.clone();
        let closing = self.closing.clone();
        let cleanup = self.cleanup.clone();
        if hosted || managed.is_some() { closing.used.store(true, Ordering::Relaxed); }
        let run = move || {
            if cancelled.load(Ordering::Relaxed) != 0 {
                return;
            }
            let size = (request.cols, request.rows);
            let attached = delegation.is_some();
            let mut replay = None;
            let mut notice = None;
            let direct = || crate::stream::Prepared::spawn(stream.as_ref(), || P::spawn(&request));
            let result = if let Some(token) = delegation {
                let attached = match claimed {
                    Some(receiver) => receiver.recv().unwrap_or_else(|_| Err(PlatformError::new(0, "console attachment worker stopped"))),
                    None => P::attach_delegated_console(&token),
                };
                attached.inspect(|spawned| {
                    tracing::info!(pid = spawned.pty.pid(), "delegated console attached");
                    spawned.pty.resize(size.0, size.1);
                })
            } else if elevated {
                P::spawn_elevated(&request)
            } else if hosted || managed.is_some() {
                let result = match managed {
                    Some(id) => crate::pty_host::resume::<P>(id).map_err(crate::pty_host::SpawnError::Failed),
                    None => {
                        let attach = previous.and_then(|id| restore.lock().unwrap().remove(&id));
                        crate::pty_host::spawn::<P>(&request, &title, profile_id.as_deref(), stream.as_ref(), attach)
                    }
                };
                match result {
                    Ok(connection) => {
                        if let Some((cols, rows)) = connection.previous_size {
                            let mut fresh = terminal.lock().blank_for_replay(Size::new(cols.into(), rows.into()));
                            fresh.feed_replay(&connection.replay);
                            replay = Some((fresh, (cols, rows)));
                        }
                        Ok(connection.spawned)
                    }
                    Err(crate::pty_host::SpawnError::Unavailable(error)) => {
                        static SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                        tracing::warn!("persistent terminal host unavailable, using direct spawn: {error}");
                        notice = crate::pty_host::foreign_notice(&error, &SHOWN);
                        direct()
                    }
                    Err(crate::pty_host::SpawnError::Failed(error)) => Err(PlatformError::new(-1, error.to_string())),
                }
            } else {
                direct()
            };
            let missing_folder = if attached || replay.is_some() { None } else { missing_folder(request.cwd.as_deref()) };
            let ready = Ready { key, terminal, clear, replay, size, notice, missing_folder, result: Some(result), cancelled, cleanup, closing };
            if sender.send(ready).is_ok() {
                wake();
            }
        };
        if let Some(name) = worker_name {
            std::thread::Builder::new().name(name.into()).spawn(run)?;
        } else {
            self.queue.send(Box::new(run)).map_err(|_| std::io::Error::other("local spawn worker stopped"))?;
        }
        self.pending.insert(key, pending);
        Ok(())
    }

    pub fn resuming(&self) -> bool {
        self.pending.values().any(|pending| pending.resuming)
    }

    pub fn pending(&mut self, key: Key) -> Option<&mut Pending> {
        self.pending.get_mut(&key)
    }

    pub fn discard_input(&mut self, pane: PaneId) {
        for (&(_, destination), pending) in &mut self.pending {
            pending.input.retain(|queued| queued.origin.is_none_or(|origin| origin != pane && destination != pane));
        }
    }

    pub fn move_pending(&mut self, from: Key, to: Key) {
        if let Some(pending) = self.pending.remove(&from) { self.pending.insert(to, pending); }
    }

    fn take_matching(&mut self, key: Key, marker: &Arc<AtomicU8>) -> Option<Pending> {
        if !Arc::ptr_eq(&self.pending.get(&key)?.cancelled, marker) { return None; }
        self.take_pending(key)
    }

    pub fn take_pending(&mut self, key: Key) -> Option<Pending> {
        self.pending.remove(&key)
    }

    pub fn cancel_window(&mut self, window: WindowId, keep: &std::collections::HashSet<PaneId>) {
        self.pending.retain(|(id, pane), pending| {
            if *id != window { return true; }
            if keep.contains(pane) { pending.cancelled.store(RESTARTING, Ordering::Relaxed); }
            false
        });
    }

    pub fn next(&self) -> Option<Ready> {
        self.ready.try_recv().ok()
    }
}

#[cfg(test)]
#[path = "../test/local_spawn.rs"]
mod tests;
