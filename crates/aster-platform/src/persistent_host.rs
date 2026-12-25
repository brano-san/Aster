use super::{FrameWriter, streaming_reader, decode_request, put, read_frame, take, write_frame, Reader, Writer, DATA, ERROR, EXIT, HELLO, KILL, READY, RESIZE, SPAWN};
use crate::{PlatformError, Pty, SpawnRequest, Spawned};
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read};
use super::client_io::{write_blocks, status, Commands, Keys};
use std::sync::atomic::{AtomicBool,AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

const ATTACH: u8 = 8;
pub(super) const DETACH: u8 = 9;
const LIST: u8 = 10;
const SESSIONS: u8 = 11;
const REPLAY: u8 = 12;
pub(super) const RAW_DATA: u8 = 13;
const FORCE_RESIZE: u8 = 14;
const KILL_DETACHED: u8 = 15;
pub(super) const PROTECTED_INPUT: u8 = 16;
const LIST_DETACHED: u8 = 17;
const ATTACH_DETACHED: u8 = 18;
const PROFILE_SPAWN: u8 = 19;
const LOGIN_READY: u8 = 20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Attachment { New, Existing, Detached }
const REPLAY_LIMIT: usize = 2 * 1024 * 1024;
const OUTPUT_QUEUE: usize = 64;

pub struct Connection {
    reader: Reader,
    writer: Writer,
    streaming: Box<dyn FnOnce() -> io::Result<()> + Send>,
    abort: Box<dyn FnOnce() + Send>,
}

impl Connection {
    pub fn new(reader: Reader, writer: Writer, streaming: impl FnOnce() -> io::Result<()> + Send + 'static) -> Self {
        Self { reader, writer, streaming: Box::new(streaming), abort: Box::new(|| {}) }
    }

    pub fn with_abort(mut self, abort: impl FnOnce() + Send + 'static) -> Self {
        self.abort = Box::new(abort);
        self
    }
}

pub trait Listener {
    fn handover_files(&self) -> io::Result<Vec<std::fs::File>> { Err(io::ErrorKind::Unsupported.into()) }
    fn accept(&mut self, timeout: Duration) -> io::Result<Option<Connection>>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: u64,
    pub pid: u32,
    pub profile_id: Option<String>,
    pub title: String,
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
}

fn number<const N: usize>(input: &mut &[u8]) -> Option<[u8; N]> {
    let (head, tail) = input.split_at_checked(N)?;
    *input = tail;
    head.try_into().ok()
}

fn encode_sessions(sessions: &[SessionInfo], profiles: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    for session in sessions {
        bytes.extend(session.id.to_le_bytes());
        bytes.extend(session.pid.to_le_bytes());
        put(&mut bytes, &session.title);
        put(&mut bytes, &session.cwd);
        bytes.extend(session.cols.to_le_bytes());
        bytes.extend(session.rows.to_le_bytes());
        if profiles { put(&mut bytes, session.profile_id.as_deref().unwrap_or_default()); }
    }
    bytes
}

fn decode_sessions(mut bytes: &[u8], profiles: bool) -> Option<Vec<SessionInfo>> {
    let mut sessions = Vec::new();
    while !bytes.is_empty() {
        sessions.push(SessionInfo {
            id: u64::from_le_bytes(number(&mut bytes)?),
            pid: u32::from_le_bytes(number(&mut bytes)?),
            title: take(&mut bytes)?,
            cwd: take(&mut bytes)?,
            cols: u16::from_le_bytes(number(&mut bytes)?),
            rows: u16::from_le_bytes(number(&mut bytes)?),
            profile_id: if profiles { Some(take(&mut bytes)?).filter(|id| !id.is_empty()) } else { None },
        });
    }
    Some(sessions)
}

#[derive(Default)]
struct Replay(VecDeque<u8>);

impl Replay {
    fn restore(mut bytes: Vec<u8>) -> Self {
        bytes.drain(..bytes.len().saturating_sub(REPLAY_LIMIT));
        bytes.shrink_to(REPLAY_LIMIT);
        Self(bytes.into())
    }

    fn push(&mut self, bytes: &[u8]) {
        let bytes = &bytes[bytes.len().saturating_sub(REPLAY_LIMIT)..];
        self.0.drain(..(self.0.len() + bytes.len()).saturating_sub(REPLAY_LIMIT));
        crate::chunk_reader::append_bounded(&mut self.0, bytes, REPLAY_LIMIT);
    }

    fn snapshot(&self) -> Vec<u8> {
        let (head, tail) = self.0.as_slices();
        [head, tail].concat()
    }
}

struct State {
    info: SessionInfo,
    replay: Replay,
    protected: Option<Box<aster_core::protected_output::ProtectedOutput>>,
    protected_origin: Option<u64>,
    attached: HashMap<u64, crate::host_backlog::Publisher>,
    claimed: bool,
    ended: bool,
    exit: Option<u32>,
}

impl State {
    fn publish(&mut self, input: &[u8]) {
        use std::borrow::Cow;
        let clean = self.protected.as_mut().map_or(Cow::Borrowed(input), |filter| filter.filter_chunk(input));
        self.replay.push(&clean);
        let mut live = None;
        let mut filtered = None;
        let origin = self.protected_origin;
        self.attached.retain(|id, tx| {
            let block = match &clean {
                Cow::Owned(bytes) if Some(*id) != origin => filtered.get_or_insert_with(|| Arc::from(bytes.as_slice())),
                _ => live.get_or_insert_with(|| Arc::from(input)),
            };
            tx.push(block)
        });
    }

    fn commit_tail(&mut self, tail: Vec<u8>) {
        let origin = self.protected_origin.take();
        if tail.is_empty() { return; }
        self.replay.push(&tail);
        if !self.attached.is_empty() {
            let block = Arc::from(tail);
            self.attached.retain(|id, tx| Some(*id) == origin || tx.push(&block));
        }
    }

    fn retire(&mut self, now: std::time::Instant) {
        if let Some(mut filter) = self.protected.take_if(|filter| filter.retired(now)) {
            self.commit_tail(filter.take_retired_tail(now));
        }
    }

    fn finish_filter(&mut self) {
        if let Some(filter) = self.protected.take() {
            self.commit_tail(filter.final_tail());
        }
    }
}

enum Input { Bytes(u8,Vec<u8>,Arc<crate::host_backlog::Control>), Flush(SyncSender<()>) }

fn flush_inputs<'a>(inputs: impl IntoIterator<Item = &'a super::input::Queue<Input>>, deadline: std::time::Instant) -> io::Result<()> {
    let mut replies = Vec::new();
    for input in inputs {
        let (ack,rx) = sync_channel(1);
        let credit = input.reserve(0, deadline, || false)?;
        input.send(Input::Flush(ack), credit)?;
        replies.push(rx);
    }
    wait_for_flushes(&replies, deadline, Instant::now, Receiver::recv_timeout)
}

fn wait_for_flushes(replies: &[Receiver<()>], deadline: Instant, mut now: impl FnMut() -> Instant,
    mut wait: impl FnMut(&Receiver<()>, Duration) -> Result<(), RecvTimeoutError>) -> io::Result<()> {
    for rx in replies {
        let remaining = deadline.checked_duration_since(now()).ok_or(io::ErrorKind::TimedOut)?;
        wait(rx, remaining).map_err(|_| io::ErrorKind::TimedOut)?;
    }
    Ok(())
}

type WaitChild = Box<dyn FnOnce() -> Option<u32> + Send>;

struct Entry {
    resize: Mutex<()>,
    executing: Arc<RwLock<()>>,
    wait: Mutex<Option<WaitChild>>,
    stop_reader: AtomicBool,
    closing: AtomicBool,
    master: Option<std::fs::File>,
    pty: Box<dyn Pty>,
    input: super::input::Queue<Input>,
    state: Mutex<State>,
}

impl Entry {
    fn kill(&self) {
        self.closing.store(true, Ordering::Release);
        self.pty.kill();
    }
}

type Spawn<'a> = dyn Fn(&SpawnRequest, &str) -> Result<Spawned, PlatformError> + 'a;

#[cfg(test)]
thread_local! { static FREEZE_WATCH: std::cell::RefCell<Option<std::sync::mpsc::Sender<()>>> = const { std::cell::RefCell::new(None) }; }

pub struct Host {
    transfer: RwLock<()>,
    freezing: AtomicBool,
    paused: Mutex<()>,
    resumed: Condvar,
    next: AtomicU64,
    sessions: Mutex<HashMap<u64, Arc<Entry>>>,
}

#[cfg(test)]
thread_local! {
    static RESIZE_WAIT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

thread_local! {
    static READ_UNTIL: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

pub fn body_timeout(now: std::time::Instant) -> io::Result<Option<Duration>> {
    READ_UNTIL.get().map(|limit| limit.checked_duration_since(now)
        .filter(|left| !left.is_zero()).ok_or_else(|| io::ErrorKind::TimedOut.into())).transpose()
}

fn attachment_body(reader: &mut dyn Read, size: usize) -> io::Result<Vec<u8>> {
    struct Reset(Option<std::time::Instant>);
    impl Drop for Reset { fn drop(&mut self) { READ_UNTIL.set(self.0); } }
    let _reset = Reset(READ_UNTIL.replace(Some(std::time::Instant::now() + Duration::from_secs(1))));
    let bytes = super::read_payload(reader, size)?;
    body_timeout(std::time::Instant::now())?;
    Ok(bytes)
}

impl Host {
    pub fn new(first_id: u64) -> Self {
        Self { transfer: RwLock::new(()),freezing: AtomicBool::new(false), paused: Mutex::new(()), resumed: Condvar::new(),next: AtomicU64::new(first_id), sessions: Mutex::new(HashMap::new()) }
    }

    fn thaw(&self) {
        let _guard = self.paused.lock().unwrap();
        self.freezing.store(false, Ordering::Release);
        self.resumed.notify_all();
    }

    fn wait_until_thawed(&self, stopped: &AtomicBool) {
        self.until_resumed(stopped, self.paused.lock().unwrap(), |guard| {
            #[cfg(test)]
            FREEZE_WATCH.with_borrow(|watch| { if let Some(tx) = watch { let _ = tx.send(()); } });
            self.resumed.wait(guard).unwrap()
        });
    }

    fn until_resumed<T>(&self, stopped: &AtomicBool, mut guard: T, mut wait: impl FnMut(T) -> T) {
        while self.freezing.load(Ordering::Acquire) && !stopped.load(Ordering::Acquire) {
            guard = wait(guard);
        }
    }

    fn stop_reader(&self, entry: &Entry) {
        {
            let _guard = self.paused.lock().unwrap();
            entry.stop_reader.store(true, Ordering::Release);
            self.resumed.notify_all();
        }
        entry.pty.wake_host_reader();
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.lock().unwrap().is_empty()
    }

    fn get(&self, id: u64) -> Option<Arc<Entry>> {
        self.sessions.lock().unwrap().get(&id).cloned()
    }

    fn list_sessions(&self, detached: bool) -> Vec<SessionInfo> {
        let sessions = self.sessions.lock().unwrap();
        sessions.values().filter_map(|entry| {
            let state = entry.state.lock().unwrap();
            (!state.ended && (!detached || state.attached.is_empty())).then(|| state.info.clone())
        }).collect()
    }

    fn spawn(self: &Arc<Self>, req: SpawnRequest, profile_id: Option<String>, title: String, options: String, spawn: &Spawn<'_>) -> Result<(u64, Arc<Entry>), PlatformError> {
        let spawned = spawn(&req, &options)?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let info = SessionInfo { id, profile_id, pid: spawned.pty.pid(), title, cwd: req.cwd.map(|cwd| cwd.to_string_lossy().into_owned()).unwrap_or_default(), cols: req.cols, rows: req.rows };
        self.install(info,Vec::new(),spawned)
    }

    pub fn adopt(self: &Arc<Self>, info: SessionInfo,replay: Vec<u8>,spawned: Spawned) -> Result<(),PlatformError> {
        self.install(info,replay,spawned).map(|_| ())
    }

    pub fn with_handover(&self,token: &str, send: impl FnOnce(crate::host_transfer::Bundle, Vec<std::fs::File>) -> io::Result<()>) -> io::Result<()> {
        let entries: Vec<_> = self.sessions.lock().unwrap().values().cloned().collect();
        if entries.len() > crate::host_transfer::MAX_SESSIONS || entries.iter().any(|e| e.master.is_none()) { return Err(io::ErrorKind::Unsupported.into()); }
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        self.freezing.store(true,Ordering::Release);
        for entry in &entries { entry.pty.wake_host_reader(); }
        let result = (|| {
            let _guard = self.transfer.write().unwrap();
            flush_inputs(entries.iter().filter(|e| !e.state.lock().unwrap().ended).map(|e| &e.input),deadline)?;
            let mut sessions = Vec::new();
            let mut files = Vec::new();
            let mut budget = crate::host_transfer::MAX_TOTAL;
            for entry in entries {
                let mut state = entry.state.lock().unwrap();
                if state.ended { return Err(io::ErrorKind::WouldBlock.into()); }
                if !state.attached.is_empty() || state.protected.as_ref().is_some_and(|filter| !filter.retired(std::time::Instant::now())) {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                state.finish_filter();
                budget = budget.checked_sub(state.replay.0.len()).ok_or(io::ErrorKind::OutOfMemory)?;
                let startup = entry.pty.handover_startup().map(|p| p.to_str().ok_or(io::ErrorKind::InvalidData)).transpose()?.unwrap_or("").to_owned();
                sessions.push(crate::host_transfer::Session { info:state.info.clone(),replay:state.replay.snapshot(),startup });
                files.push(entry.master.as_ref().unwrap().try_clone()?);
            }
            send(crate::host_transfer::Bundle { next:self.next.load(Ordering::Acquire),token:token.into(),sessions },files)
        })();
        self.thaw();
        result
    }

    fn install(self: &Arc<Self>,info: SessionInfo,replay: Vec<u8>,spawned: Spawned) -> Result<(u64,Arc<Entry>),PlatformError> {
        self.install_with(info, replay, spawned, |job| std::thread::Builder::new().name("aster-persistent-wait".into()).spawn(job).map(drop))
    }

    fn install_with(self: &Arc<Self>, info: SessionInfo, replay: Vec<u8>, spawned: Spawned,
        start_waiter: impl FnOnce(Box<dyn FnOnce() + Send>) -> io::Result<()>) -> Result<(u64, Arc<Entry>), PlatformError> {
        let Spawned { pty,mut reader,mut writer,mut raw,wait } = spawned;
        let id = info.id;
        let (input, incoming) = super::input::channel::<Input>(16);
        let master = if raw.is_none() { pty.handover_master() } else { None };
        let executing = Arc::<RwLock<()>>::default();
        let entry = Arc::new(Entry { resize: Mutex::new(()), executing: executing.clone(), wait: Mutex::new(Some(wait)), stop_reader: AtomicBool::new(false), closing: AtomicBool::new(false), master,pty, input, state: Mutex::new(State { info, replay: Replay::restore(replay), protected: None, protected_origin: None, attached: HashMap::new(), claimed: false, ended: false, exit: None }) });
        if !entry.pty.login_ready() {
            let session = Arc::downgrade(&entry);
            entry.pty.on_login(Box::new(move || {
                if let Some(session) = session.upgrade() {
                    for client in session.state.lock().unwrap().attached.values() { client.login_complete(); }
                }
            }));
        }
        self.sessions.lock().unwrap().insert(id, entry.clone());
        let (drained, drained_rx) = channel::<()>();
        let output = entry.clone();
        let gating = self.clone();
        let read = std::thread::Builder::new().name("aster-persistent-output".into()).spawn(move || {
            let _drained = drained;
            let mut buf = vec![0; 64 * 1024];
            while !output.stop_reader.load(Ordering::Acquire) {
                let guard = if output.master.is_some() {
                    if gating.freezing.load(Ordering::Acquire) { gating.wait_until_thawed(&output.stop_reader); continue; }
                    let lock = gating.transfer.read().unwrap();
                    if output.stop_reader.load(Ordering::Acquire) { break; }
                    if gating.freezing.load(Ordering::Acquire) { continue; }
                    Some(lock)
                } else { None };
                match output.pty.host_readable() {
                    Ok(true) if output.stop_reader.load(Ordering::Acquire) => break,
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
                let n = match reader.read(&mut buf) { Ok(0) => break,Ok(n) => n,Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,Err(_) => break };
                let lagging: Vec<_> = {
                    let mut state = output.state.lock().unwrap();
                    if state.ended { break; }
                    state.publish(&buf[..n]);
                    state.attached.values().filter_map(crate::host_backlog::Publisher::lag).collect()
                };
                drop(guard);
                for client in lagging {
                    client.wait(crate::host_backlog::STALLED_STEPS, || output.closing.load(Ordering::Acquire)
                        || output.stop_reader.load(Ordering::Acquire) || gating.freezing.load(Ordering::Acquire));
                }
            }
        });
        let host = self.clone();
        let ending = entry.clone();
        let waiter = start_waiter(Box::new(move || {
            let Some(wait) = ending.wait.lock().unwrap().take() else { return };
            let code = wait();
            ending.closing.store(true, Ordering::Release);
            if drained_rx.recv_timeout(Duration::from_secs(2)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                host.stop_reader(&ending);
            }
            let attached = {
                let mut state = ending.state.lock().unwrap();
                state.finish_filter();
                state.ended = true;
                state.exit = code;
                std::mem::take(&mut state.attached)
            };
            host.sessions.lock().unwrap().remove(&id);
            drop(attached);
        }));
        let protected = entry.pty.protected_writer();
        let writing = std::thread::Builder::new().name("aster-persistent-input".into()).spawn(move || {
            for (input, _credit) in &incoming.messages {
                let (kind,bytes,control) = match input { Input::Flush(tx) => { let _ = tx.send(()); continue; }, Input::Bytes(k,b,control) => (k,b,control) };
                let _access = executing.read().unwrap();
                if control.revoked() { continue; }
                if let Some(send) = protected.as_ref().filter(|_| kind == PROTECTED_INPUT) {
                    if send(bytes).is_err() { break; }
                    continue;
                }
                let target = if kind == RAW_DATA { raw.as_mut().unwrap_or(&mut writer) } else { &mut writer };
                if write_blocks(target, &bytes, || control.revoked()).is_err() { break; }
            }
        });
        if let Err(e) = read.and(waiter).and(writing) {
            self.sessions.lock().unwrap().remove(&id);
            self.stop_reader(&entry);
            entry.kill();
            if let Some(wait) = entry.wait.lock().unwrap().take() { wait(); }
            return Err(PlatformError::new(-1, e.to_string()));
        }
        Ok((id, entry))
    }

    pub fn serve(self: &Arc<Self>, connection: Connection, token: &str, spawn: &Spawn<'_>) -> io::Result<()> {
        let Connection { mut reader, mut writer, streaming, abort } = connection;
        match read_frame(&mut *reader)? {
            Some((HELLO, given)) if given == token.as_bytes() => write_frame(&mut *writer, READY, &[PROTECTED_INPUT, PROFILE_SPAWN, LOGIN_READY])?,
            None => return Ok(()),
            Some((HELLO, _)) => {
                write_frame(&mut *writer, ERROR, b"stale terminal host token")?;
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "wrong host token"));
            }
            _ => return Err(io::Error::new(io::ErrorKind::PermissionDenied, "wrong host token")),
        }
        let mut spawned_here = HashMap::new();
        while let Some((kind, payload)) = read_frame(&mut *reader)? {
            match (kind, payload.as_slice()) {
                (LIST | LIST_DETACHED, [] | [PROFILE_SPAWN]) => write_frame(&mut *writer, SESSIONS, &encode_sessions(&self.list_sessions(kind == LIST_DETACHED), !payload.is_empty()))?,
                (SPAWN | PROFILE_SPAWN, mut bytes) => {
                    let profile_id = if kind == PROFILE_SPAWN {
                        Some(take(&mut bytes).ok_or(io::ErrorKind::InvalidData)?).filter(|id| !id.is_empty())
                    } else { None };
                    let result = take(&mut bytes).zip(take(&mut bytes)).zip(decode_request(bytes))
                        .ok_or_else(|| PlatformError::new(-1, "bad spawn request"))
                        .and_then(|((title, options), req)| self.spawn(req, profile_id, title, options, spawn));
                    match result {
                        Ok((id, entry)) => {
                            if let Err(error) = write_frame(&mut *writer, READY, &id.to_le_bytes()) {
                                let mut state = entry.state.lock().unwrap();
                                if !state.ended && !state.claimed {
                                    state.ended = true;
                                    drop(state);
                                    entry.kill();
                                }
                                return Err(error);
                            }
                            spawned_here.insert(id, entry);
                        }
                        Err(e) => write_frame(&mut *writer, ERROR, e.message.as_bytes())?,
                    }
                }
                (ATTACH | ATTACH_DETACHED | KILL | KILL_DETACHED, bytes) if bytes.len() == 8 ||
                    (matches!(kind, ATTACH | ATTACH_DETACHED) && bytes.get(8..) == Some(&[LOGIN_READY])) => {
                    let id = u64::from_le_bytes(bytes[..8].try_into().unwrap());
                    if matches!(kind, KILL | KILL_DETACHED) {
                        if let Some(entry) = self.get(id) {
                            let mut state = entry.state.lock().unwrap();
                            if !state.ended && (kind == KILL || state.attached.is_empty()) {
                                state.ended = true;
                                drop(state);
                                entry.kill();
                            }
                        }
                        write_frame(&mut *writer, READY, &[])?;
                    } else {
                        let fresh = spawned_here.remove(&id);
                        let mode = if kind == ATTACH_DETACHED { Attachment::Detached } else if fresh.is_some() { Attachment::New } else { Attachment::Existing };
                        if let Some(entry) = fresh.or_else(|| self.get(id)) {
                            streaming()?;
                            return self.attach(entry, reader, writer, abort, mode, bytes.len() == 9);
                        }
                        write_frame(&mut *writer, ERROR, b"terminal session has ended")?;
                    }
                }
                _ => write_frame(&mut *writer, ERROR, b"unexpected terminal host request")?,
            }
        }
        Ok(())
    }

    fn attach(&self, entry: Arc<Entry>, reader: Reader, mut writer: Writer, abort: Box<dyn FnOnce() + Send>, mode: Attachment, watch_login: bool) -> io::Result<()> {
        let connection = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = crate::host_backlog::subscribe();
        let wake = entry.input.interrupt();
        let control = tx.control(Box::new(move || { wake(); abort(); }));
        let snapshot = {
            let mut state = entry.state.lock().unwrap();
            if mode == Attachment::Detached && (!state.attached.is_empty() || entry.executing.try_write().is_err()) {
                drop(state);
                return write_frame(&mut *writer, ERROR, b"terminal session already attached");
            }
            if state.ended && mode != Attachment::New {
                None
            } else {
                state.retire(std::time::Instant::now());
                let ended = state.ended.then_some(state.exit);
                if ended.is_none() {
                    state.claimed = true;
                    if watch_login && entry.pty.login_ready() { tx.login_complete(); }
                    state.attached.insert(connection, tx);
                }
                Some((state.info.id, state.info.pid, state.replay.snapshot(), ended))
            }
        };
        let Some((id, pid, replay, ended)) = snapshot else { return write_frame(&mut *writer, ERROR, b"terminal session has ended") };
        if let Some(code) = ended {
            write_frame(&mut *writer, READY, &pid.to_le_bytes())?;
            write_frame(&mut *writer, REPLAY, &replay)?;
            return write_frame(&mut *writer, EXIT, &code.unwrap_or(u32::MAX).to_le_bytes());
        }
        let output_entry = entry.clone();
        let output_control = control.clone();
        let output = std::thread::Builder::new().name("aster-persistent-attach".into()).spawn(move || {
            let mut write = || {
                write_frame(&mut *writer, READY, &pid.to_le_bytes())?;
                write_frame(&mut *writer, REPLAY, &replay)?;
                let mut stream = FrameWriter::new(&mut *writer);
                let mut notified = !watch_login;
                if !rx.drain(|bytes| {
                    if !bytes.is_empty() { return stream.send(DATA, bytes); }
                    if !notified { notified = true; stream.send(LOGIN_READY, &[])?; }
                    Ok(())
                })? {
                    return write_frame(&mut *writer, ERROR, b"terminal attachment fell behind");
                }
                let ended = {
                    let state = output_entry.state.lock().unwrap();
                    state.ended.then_some(state.exit)
                };
                match ended {
                    Some(code) => write_frame(&mut *writer, EXIT, &code.unwrap_or(u32::MAX).to_le_bytes()),
                    None => write_frame(&mut *writer, ERROR, b"terminal attachment closed"),
                }
            };
            if write().is_err() { output_control.revoke(); }
        });
        let result = output.and_then(|_| Self::attached(id, connection, &entry, control, &mut streaming_reader(reader)));
        entry.state.lock().unwrap().attached.remove(&connection);
        result
    }

    fn attached(id: u64, connection: u64, entry: &Entry, control: Arc<crate::host_backlog::Control>, reader: &mut dyn Read) -> io::Result<()> {
        while let Some((kind, size)) = super::read_header(reader)? {
            if control.revoked() { break; }
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            let credit = match kind {
                PROTECTED_INPUT | DATA | RAW_DATA => Some(entry.input.reserve(size, deadline, || control.revoked())?),
                RESIZE | FORCE_RESIZE if size == 4 => None,
                KILL | DETACH if size == 8 => None,
                _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected terminal attachment request")),
            };
            let payload = attachment_body(reader, size)?;
            let _access = entry.executing.read().unwrap();
            if control.revoked() || entry.stop_reader.load(Ordering::Acquire) { break; }
            match (kind, payload.as_slice()) {
                (PROTECTED_INPUT, bytes) => {
                    let mut state = entry.state.lock().unwrap();
                    if state.protected.is_none() { state.protected_origin = Some(connection); }
                    if state.protected_origin != Some(connection) { state.protected_origin = None; }
                    state.protected.get_or_insert_with(Default::default).begin_echo(bytes);
                    drop(state);
                    entry.input.send(Input::Bytes(PROTECTED_INPUT, payload, control.clone()), credit.unwrap())?;
                }
                (DATA | RAW_DATA, _) => entry.input.send(Input::Bytes(kind, payload, control.clone()), credit.unwrap())?,
                (RESIZE | FORCE_RESIZE, &[a, b, c, d]) => {
                    #[cfg(test)]
                    if let Some(wait) = RESIZE_WAIT.take() { wait(); }
                    let _resize = entry.resize.lock().unwrap();
                    if control.revoked() || entry.stop_reader.load(Ordering::Acquire) { break; }
                    let (cols, rows) = (u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d]));
                    {
                        let mut state = entry.state.lock().unwrap();
                        (state.info.cols, state.info.rows) = (cols, rows);
                    }
                    if kind == FORCE_RESIZE { entry.pty.force_resize(cols, rows); }
                    else { entry.pty.resize(cols, rows); }
                }
                (KILL, bytes) if bytes == id.to_le_bytes() => entry.kill(),
                (DETACH, bytes) if bytes == id.to_le_bytes() => break,
                _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected terminal attachment request")),
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.0) }
}

impl std::error::Error for Refused {}

pub struct Client {
    connection: Connection,
    protected: bool,
    profiles: bool,
    watch_login: bool,
}

impl Client {
    pub fn connect(mut connection: Connection, token: &str) -> io::Result<Self> {
        write_frame(&mut *connection.writer, HELLO, token.as_bytes())?;
        let mut client = Self { connection, protected: false, profiles: false, watch_login: false };
        client.protected = match read_frame(&mut *client.connection.reader)? {
            Some((READY, features)) => { client.watch_login = features.contains(&LOGIN_READY); client.profiles = features.contains(&PROFILE_SPAWN); features.contains(&PROTECTED_INPUT) },
            Some((ERROR, payload)) => return Err(io::Error::other(Refused(String::from_utf8_lossy(&payload).into_owned()))),
            _ => return Err(io::Error::new(io::ErrorKind::Unsupported, "terminal host did not negotiate the protocol version")),
        };
        Ok(client)
    }

    fn expect(&mut self, expected: u8) -> io::Result<Vec<u8>> {
        match read_frame(&mut *self.connection.reader)? {
            Some((kind, payload)) if kind == expected => Ok(payload),
            Some((ERROR, payload)) => Err(io::Error::other(String::from_utf8_lossy(&payload).into_owned())),
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected terminal host response")),
        }
    }

    pub fn spawn(&mut self, req: &SpawnRequest, title: &str, options: &str) -> io::Result<u64> {
        self.spawn_profile(req, title, options, None)
    }

    pub fn spawn_profile(&mut self, req: &SpawnRequest, title: &str, options: &str, profile: Option<&str>) -> io::Result<u64> {
        let mut payload = Vec::new();
        let kind = if let Some(id) = profile.filter(|_| self.profiles) { put(&mut payload, id); PROFILE_SPAWN } else { SPAWN };
        put(&mut payload, title);
        put(&mut payload, options);
        payload.extend(super::checked_request(req)?);
        write_frame(&mut *self.connection.writer, kind, &payload)?;
        let id = self.expect(READY)?;
        id.try_into().map(u64::from_le_bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad terminal session id"))
    }

    pub fn list(&mut self) -> io::Result<Vec<SessionInfo>> { self.session_list(LIST) }

    pub fn detached(&mut self) -> io::Result<Vec<SessionInfo>> { self.session_list(LIST_DETACHED) }

    fn session_list(&mut self, kind: u8) -> io::Result<Vec<SessionInfo>> {
        write_frame(&mut *self.connection.writer, kind, if self.profiles { &[PROFILE_SPAWN] } else { &[] })?;
        decode_sessions(&self.expect(SESSIONS)?, self.profiles).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad terminal session list"))
    }

    pub fn kill(&mut self, id: u64) -> io::Result<()> {
        self.kill_session(KILL, id)
    }

    pub fn kill_detached(&mut self, id: u64) -> io::Result<()> {
        self.kill_session(KILL_DETACHED, id)
    }

    fn kill_session(&mut self, kind: u8, id: u64) -> io::Result<()> {
        write_frame(&mut *self.connection.writer, kind, &id.to_le_bytes())?;
        self.expect(READY).map(|_| ())
    }

    pub fn attach(self, id: u64) -> io::Result<(Spawned, Vec<u8>)> { self.attach_session(id, ATTACH, false) }

    pub fn attach_detached(self, id: u64) -> io::Result<(Spawned, Vec<u8>)> { self.attach_session(id, ATTACH_DETACHED, false) }

    pub fn attach_fresh(self, id: u64) -> io::Result<Spawned> {
        self.attach_session(id, ATTACH, true).map(|(spawned, _)| spawned)
    }

    fn attach_session(mut self, id: u64, kind: u8, fresh: bool) -> io::Result<(Spawned, Vec<u8>)> {
        let mut request = id.to_le_bytes().to_vec();
        if self.watch_login { request.push(LOGIN_READY); }
        write_frame(&mut *self.connection.writer, kind, &request)?;
        let pid = status(&self.expect(READY)?)?;
        let mut replay = self.expect(REPLAY)?;
        let cursor = if fresh { crate::chunk_reader::Cursor::with_prefix(std::mem::take(&mut replay)) } else { Default::default() };
        let Connection { reader, writer, streaming, abort } = self.connection;
        streaming()?;
        let commands = Commands::start("aster-persistent-client-write", writer, abort)?;
        let (out_tx, out_rx) = sync_channel(OUTPUT_QUEUE);
        let (exit_tx, exit_rx) = channel();
        let closed: Arc<(Mutex<bool>, Condvar)> = Arc::default();
        let lost = Arc::new(AtomicBool::new(false));
        let login = Arc::<crate::LoginGate>::default();
        let remote = Remote { login: login.clone(), commands, id, pid, protected: self.protected, closed: closed.clone(), lost: lost.clone() };
        let stop = remote.commands.clone();
        std::thread::Builder::new().name("aster-persistent-client-read".into()).spawn(move || {
            let mut exit = None;
            let mut reader = streaming_reader(reader);
            while let Ok(Some((kind, payload))) = read_frame(&mut reader) {
                match kind {
                    LOGIN_READY if self.watch_login && payload.is_empty() => login.complete(),
                    DATA => if out_tx.send(payload).is_err() { break },
                    EXIT => {
                        exit = status(&payload).ok();
                        break;
                    }
                    _ => break,
                }
            }
            let _ = stop.send((EXIT, Vec::new()));
            drop(out_tx);
            lost.store(exit.is_none(), Ordering::Release);
            let _ = exit_tx.send(exit.filter(|&code| code != u32::MAX));
            *closed.0.lock().unwrap() = true;
            closed.1.notify_all();
        })?;
        Ok((Spawned {
            writer: Box::new(Keys(remote.commands.clone(), DATA)),
            raw: Some(Box::new(Keys(remote.commands.clone(), RAW_DATA))),
            pty: Box::new(remote),
            reader: Box::new(super::Output { rx: out_rx, cursor }),
            wait: Box::new(move || exit_rx.recv().ok().flatten()),
        }, replay))
    }
}

struct Remote {
    login: Arc<crate::LoginGate>,
    commands: Commands,
    protected: bool,
    id: u64,
    pid: u32,
    closed: Arc<(Mutex<bool>, Condvar)>,
    lost: Arc<AtomicBool>,
}

impl Pty for Remote {
    fn login_ready(&self) -> bool { self.login.ready() }
    fn on_login(&self, notify: Box<dyn FnOnce() + Send>) { self.login.on_ready(notify); }
    fn repaints_on_resize(&self) -> bool { cfg!(windows) }

    fn protected_writer(&self) -> Option<crate::ProtectedWriter> {
        let commands = self.commands.clone();
        self.protected.then(|| Box::new(move |bytes| commands.send((PROTECTED_INPUT, bytes))) as crate::ProtectedWriter)
    }

    fn resize(&self, cols: u16, rows: u16) {
        let _ = self.commands.resize(RESIZE, cols, rows);
    }

    fn force_resize(&self, cols: u16, rows: u16) {
        let _ = self.commands.resize(FORCE_RESIZE, cols, rows);
    }

    fn kill(&self) { let _ = self.commands.send((KILL, self.id.to_le_bytes().to_vec())); }
    fn pid(&self) -> u32 { self.pid }
    fn host_session_id(&self) -> Option<u64> { Some(self.id) }
    fn lost_host_session(&self) -> Option<u64> { self.lost.load(Ordering::Acquire).then_some(self.id) }
    fn detach(&self) { let _ = self.commands.send((DETACH, self.id.to_le_bytes().to_vec())); }
    fn wait_host_close(&self, timeout: Duration) -> bool {
        let (closed, wake) = &*self.closed;
        *wake.wait_timeout_while(closed.lock().unwrap(), timeout, |closed| !*closed).unwrap().0
    }
}

impl Drop for Remote {
    fn drop(&mut self) { self.detach(); }
}

#[cfg(test)]
#[path = "../test/persistent_host.rs"]
mod tests;
