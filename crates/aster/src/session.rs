use crate::zmodem::{Note, Outcome, Transfer};
use aster_core::app::{Shared, Wake};
use aster_core::panes::PaneId;
use aster_platform::{Pty, Spawned, WindowId};
use aster_vt::fixture::{Chunking, Fixture, MAX_FILE_BYTES};
use crossbeam_channel::{bounded, unbounded, Sender};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PUMP_QUEUE: usize = 64;
const FEED_SLICE: usize = 8 * 1024;
const RAW_LIMIT: usize = 1024 * 1024;

#[derive(Clone, Default)]
pub struct RawOutput(Arc<Mutex<RawRing>>);

#[derive(Default)]
pub(crate) struct RawRing {
    output: Buffer,
    stream_end: u64,
    tails: VecDeque<PublishedTail>,
    pending: Vec<u8>,
    published: usize,
    idle_since: Option<Instant>,
}

struct PublishedTail {
    stream_at: u64,
    raw_at: u64,
    bytes: Vec<u8>,
}

impl PublishedTail {
    fn end(&self) -> u64 { self.stream_at + self.bytes.len() as u64 }
}

#[derive(Default)]
struct Buffer {
    bytes: VecDeque<u8>,
    end: u64,
}

pub type OutputReader = std::sync::Weak<Mutex<RawRing>>;

impl Buffer {
    fn append(&mut self, bytes: &[u8]) {
        self.end += bytes.len() as u64;
        let bytes = &bytes[bytes.len().saturating_sub(RAW_LIMIT)..];
        let discard = (self.bytes.len() + bytes.len()).saturating_sub(RAW_LIMIT);
        self.bytes.drain(..discard);
        self.bytes.extend(bytes);
    }

    fn copy_backwards(&self, end: u64, count: u64, out: &mut Vec<u8>) {
        let first = self.end - self.bytes.len() as u64;
        let start = end.saturating_sub(count).saturating_sub(first) as usize;
        let stop = end.saturating_sub(first) as usize;
        out.extend(self.bytes.range(start..stop).rev().copied());
    }
}

impl RawRing {
    pub fn end(&self) -> u64 { self.stream_end }

    pub fn since(&self, start: u64, limit: usize) -> (Vec<u8>, u64) {
        let requested = self.stream_end.saturating_sub(start);
        let count = requested.min(limit.min(RAW_LIMIT) as u64);
        let first = self.stream_end - count;
        let mut bytes = Vec::with_capacity(count as usize);
        let mut stream = self.stream_end;
        let mut raw = self.output.end;
        for tail in self.tails.iter().rev() {
            if tail.end() <= first { break; }
            self.output.copy_backwards(raw, stream - tail.end(), &mut bytes);
            let skip = first.saturating_sub(tail.stream_at) as usize;
            bytes.extend(tail.bytes[skip..].iter().rev().copied());
            stream = tail.stream_at;
            raw = tail.raw_at;
        }
        self.output.copy_backwards(raw, stream.saturating_sub(first), &mut bytes);
        bytes.reverse();
        let skipped = requested - bytes.len() as u64;
        (bytes, skipped)
    }

    fn prune_tails(&mut self) {
        let first = self.stream_end.saturating_sub(RAW_LIMIT as u64);
        while self.tails.front().is_some_and(|tail| tail.end() <= first) { self.tails.pop_front(); }
    }

    pub fn publish_idle(&mut self, now: Instant) {
        if self.published < self.pending.len() && self.idle_since.is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_millis(200)) {
            let suffix = &self.pending[self.published..];
            if let Some(tail) = self.tails.back_mut().filter(|tail| tail.end() == self.stream_end && tail.raw_at == self.output.end && tail.bytes.len() + suffix.len() <= FEED_SLICE) {
                tail.bytes.extend_from_slice(suffix);
            } else {
                let discard = suffix.len().saturating_sub(RAW_LIMIT);
                self.tails.push_back(PublishedTail { stream_at: self.stream_end + discard as u64, raw_at: self.output.end, bytes: suffix[discard..].to_vec() });
            }
            self.stream_end += suffix.len() as u64;
            self.published = self.pending.len();
            self.prune_tails();
        }
    }

    fn update(&mut self, bytes: &[u8], pending: Vec<u8>, now: Instant) {
        let previous = &self.pending[..self.published];
        let skip = bytes.iter().zip(previous).take_while(|(a,b)| a == b).count();
        self.published = if skip == bytes.len() {
            pending.iter().zip(&previous[skip..]).take_while(|(a,b)| a == b).count()
        } else { 0 };
        self.output.append(bytes);
        self.stream_end += (bytes.len() - skip) as u64;
        if self.stream_end == self.output.end { self.tails.clear(); }
        else { self.prune_tails(); }
        self.pending = pending;
        self.idle_since = (!self.pending.is_empty()).then_some(now);
    }
}

impl RawOutput {
    #[cfg(test)]
    pub(crate) fn append(&self, bytes: &[u8]) { self.append_with_tail(bytes, Vec::new()); }

    fn record_slice(&self, bytes: &[u8], pending: Vec<u8>, record: bool) {
        if record { self.append_with_tail(bytes, pending); } else { self.append_with_tail(&[],Vec::new()); }
    }

    fn append_with_tail(&self, bytes: &[u8], pending: Vec<u8>) {
        self.0.lock().unwrap().update(bytes, pending, Instant::now());
    }

    pub fn reader(&self) -> (OutputReader, u64) { (Arc::downgrade(&self.0), self.0.lock().unwrap().end()) }

    pub fn snapshot(&self) -> Vec<u8> {
        let ring = self.0.lock().unwrap();
        let (head, tail) = ring.output.bytes.as_slices();
        let bytes = [head, tail, &ring.pending].concat();
        bytes[bytes.len().saturating_sub(RAW_LIMIT)..].to_vec()
    }

    pub fn save(&self, pane: PaneId, downloads: impl FnOnce() -> Option<PathBuf> + Send + 'static, terminal: Shared, wake: Wake, mask: OutputMask) {
        let bytes = self.snapshot();
        save_output(pane, downloads, terminal, wake, move || Ok(OutputFile::raw(bytes, mask)));
    }
}

type OutputMask = Option<Arc<aster_core::secret_mask::Patterns>>;

pub enum OutputFile {
    Raw(Vec<u8>),
    Buffer(String),
    Archived(String, aster_vt::archive::Snapshot, Option<Arc<aster_core::secret_mask::Patterns>>),
    State(String),
    Fixture(Vec<u8>),
}

impl OutputFile {
    fn raw(mut data: Vec<u8>, mask: OutputMask) -> Self {
        if let Some(mask) = mask { mask.mask_bytes(&mut data); }
        Self::Raw(data)
    }

    pub fn buffer(text: String, archive: aster_vt::archive::Snapshot, patterns: Option<Arc<aster_core::secret_mask::Patterns>>) -> Self {
        if archive.is_empty() && patterns.is_none() { Self::Buffer(text) } else { Self::Archived(text, archive, patterns) }
    }
    pub fn save(self, pane: PaneId, downloads: impl FnOnce() -> Option<PathBuf> + Send + 'static, terminal: Shared, wake: Wake) {
        save_output(pane, downloads, terminal, wake, move || Ok(self));
    }

    fn write(&self, dir: &Path, pane: PaneId) -> io::Result<PathBuf> {
        let (name, extension, bytes) = match self {
            Self::Raw(bytes) => ("output", "bin", bytes.as_slice()),
            Self::State(text) => ("state", "txt", text.as_bytes()),
            Self::Archived(text, ..) | Self::Buffer(text) => ("buffer", "txt", text.as_bytes()),
            Self::Fixture(bytes) => ("fixture", "json", bytes.as_slice()),
        };
        std::fs::create_dir_all(dir)?;
        let mut time = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_nanos();
        loop {
            let path = dir.join(format!("aster-{name}-{pane}-{time}.{extension}"));
            let mut file = match std::fs::File::create_new(&path) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    time += 1;
                    continue;
                }
                result => result?,
            };
            let result = match self {
                Self::Archived(_, archive, patterns) => {
                    let mut reader = archive.reader().chain(bytes);
                    match patterns {
                        Some(mask) => mask.write_redacted(io::BufReader::new(reader), &mut file),
                        None => io::copy(&mut reader, &mut file).map(|_| ()),
                    }
                }
                _ => file.write_all(bytes),
            };
            if let Err(e) = result {
                drop(file);
                let _ = std::fs::remove_file(&path);
                return Err(e);
            }
            return Ok(path);
        }
    }
}

fn save_output(
    pane: PaneId,
    downloads: impl FnOnce() -> Option<PathBuf> + Send + 'static,
    terminal: Shared,
    wake: Wake,
    output: impl FnOnce() -> io::Result<OutputFile> + Send + 'static,
) {
    let report = move |message: String| {
        let clean: String = message.chars().filter(|c| !c.is_control()).collect();
        terminal.lock().feed(format!("\r\n\x1b[2m[{clean}]\x1b[0m\r\n").as_bytes());
        wake();
    };
    let notify = report.clone();
    let worker = std::thread::Builder::new().name(format!("aster-save-output-{pane}")).spawn(move || {
        let result = output().and_then(|output| {
            let dir = downloads().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Downloads folder unavailable"))?;
            output.write(&dir, pane)
        });
        notify(match result {
            Ok(path) => aster_core::i18n::tf("saved to {path}", &[("path", &path.display().to_string())]),
            Err(e) => format!("cannot save output: {e}"),
        });
    });
    if let Err(e) = worker {
        report(format!("cannot save output: {e}"));
    }
}

pub fn export_inspection(pane: PaneId, downloads: impl FnOnce() -> Option<PathBuf> + Send + 'static, source: Shared, viewer: Shared, wake: Wake, mask: OutputMask) {
    save_output(pane, downloads, viewer, wake, move || {
        let data = source.lock().inspection_recording().map_err(io::Error::other)?;
        Ok(OutputFile::raw(data, mask))
    });
}

pub fn save_fixture(pane: PaneId, downloads: impl FnOnce() -> Option<PathBuf> + Send + 'static, terminal: Shared, wake: Wake, mask: OutputMask) {
    let source = terminal.clone();
    save_output(pane, downloads, terminal, wake, move || {
        let mut fixture = source.lock().capture_fixture().map_err(io::Error::other)?;
        if let Some(mask) = mask { fixture.mask_output(|bytes| mask.mask_bytes(bytes)); }
        Ok(OutputFile::Fixture(fixture.to_json().map_err(io::Error::other)?))
    });
}

pub fn load_debug_view(source: aster_core::debug_output::Source, size: aster_vt::Size, options: aster_vt::Options) -> io::Result<aster_core::debug_output::Loaded> {
    use aster_core::debug_output::Loaded;
    use aster_core::debug_output::Source;
    let bytes = match source {
        Source::Fixture(text) => text.into_bytes(),
        Source::File { path, fixture } => {
            let mut reader = std::fs::File::open(path)?;
            if !fixture {
                let mut terminal = aster_vt::Terminal::new(size, options, Arc::new(|_| {}));
                let mut chunk = [0; FEED_SLICE];
                loop {
                    let count = reader.read(&mut chunk)?;
                    if count == 0 { return Ok(Loaded { terminal: Box::new(terminal), mismatch: false, fixture: false }); }
                    terminal.feed_replay(&chunk[..count]);
                }
            }
            let mut bytes = Vec::new();
            reader.take(MAX_FILE_BYTES as u64 + 1).read_to_end(&mut bytes)?;
            bytes
        }
    };
    let fixture = Fixture::from_json(&bytes).map_err(io::Error::other)?;
    let terminal = fixture.replay(Chunking::Captured);
    let mismatch = fixture.verify_screen(&terminal).is_err();
    Ok(Loaded { terminal: Box::new(terminal), mismatch, fixture: true })
}

pub fn verify_fixture_file(path: &Path) -> io::Result<()> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(MAX_FILE_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    let fixture = Fixture::from_json(&bytes).map_err(io::Error::other)?;
    for chunking in Chunking::ALL {
        fixture.verify(chunking).map_err(|error| io::Error::other(format!("{chunking:?}: {error}")))?;
    }
    Ok(())
}

#[derive(Default)]
struct Pacer {
    next: Option<Instant>,
}

impl Pacer {
    fn delay(&self, now: Instant) -> Duration {
        self.next.map_or(Duration::ZERO, |next| next.saturating_duration_since(now))
    }

    fn woke(&mut self, now: Instant) {
        self.next = Some(now + Duration::from_millis(8));
    }

    fn should_yield(now: Instant, drawn: Instant, cannot_draw: bool) -> bool {
        !cannot_draw && now.saturating_duration_since(drawn) >= Duration::from_millis(100)
    }
}

#[derive(Clone)]
pub struct OutputFlow {
    pub wake: Wake,
    drawn: Arc<Mutex<Instant>>,
    cannot_draw: Arc<AtomicBool>,
}

impl OutputFlow {
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let (tx, rx) = bounded(1);
        std::thread::Builder::new().name("aster-output-wake".into()).spawn(move || {
            let mut pacer = Pacer::default();
            while rx.recv().is_ok() {
                let delay = pacer.delay(Instant::now());
                if !delay.is_zero() {
                    std::thread::sleep(delay);
                    let _ = rx.try_recv();
                }
                pacer.woke(Instant::now());
                wake();
            }
        }).expect("output wake thread");
        Self { wake: Arc::new(move || { let _ = tx.try_send(()); }), drawn: Arc::new(Mutex::new(Instant::now())), cannot_draw: Default::default() }
    }

    pub fn set_drawable(&self, drawable: bool) { self.cannot_draw.store(!drawable, Ordering::Relaxed); }

    pub fn frame_drawn(&self) {
        *self.drawn.lock().unwrap() = Instant::now();
    }
}

pub struct Session {
    pub pty: Box<dyn Pty>,
    writer: Sender<Out>,
    ctx: Ctx,
    pump: Sender<Pump>,
    can_type_secret: bool,
}

pub enum SessionInput {
    Keys(Vec<u8>),
    Paste(aster_core::paste_stream::PasteJob),
}

enum Out {
    Paste(aster_core::paste_stream::PasteJob),
    Protected(Vec<u8>),
    Keys(Vec<u8>),
    Transfer(Vec<u8>),
}

enum Pump {
    Advance,
    SendFiles(Vec<PathBuf>),
    Accept,
    Cancel,
    Disconnect,
}

pub type Exit = (WindowId, PaneId, u64, Option<u32>);
pub type TransferNote = (WindowId, PaneId, u64, Note);

#[derive(Clone)]
struct Ctx {
    window: WindowId,
    pane: PaneId,
    id: u64,
    terminal: Shared,
    writer: Sender<Out>,
    notes: Sender<TransferNote>,
    flow: Arc<Mutex<OutputFlow>>,
    raw_output: RawOutput,
    log: crate::session_log::Log,
}

impl Ctx {
    fn deliver(&self, out: &mut Outcome, reader: bool) {
        let raw = out.raw.clone();
        for (bytes, record) in [(&out.terminal[..raw.start], false), (&out.terminal[raw.clone()], true), (&out.terminal[raw.end..], false)] {
            for slice in bytes.chunks(FEED_SLICE) {
                aster_vt::Terminal::feed_shared(&self.terminal,slice,|clean,tail| {
                    if record { self.log.record(clean); }
                    self.raw_output.record_slice(clean,tail,record);
                });
                let flow = self.flow.lock().unwrap().clone();
                (flow.wake)();
                if reader {
                    let drawn = *flow.drawn.lock().unwrap();
                    if Pacer::should_yield(Instant::now(), drawn, flow.cannot_draw.load(Ordering::Relaxed)) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }
        }
        for bytes in out.write.drain(..) {
            let _ = self.writer.send(Out::Transfer(bytes));
        }
        if let Some(note) = out.note {
            let _ = self.notes.send((self.window, self.pane, self.id, note));
            (self.flow.lock().unwrap().wake)();
        }
        out.clear();
    }
}

fn pump_transfers(commands: crossbeam_channel::Receiver<Pump>, transfer: &Mutex<Transfer>, writer: &Sender<Out>, deliver: impl Fn(&mut Outcome)) {
    use crossbeam_channel::{RecvTimeoutError, TryRecvError};
    let mut active = false;
    let mut status = Outcome::default();
    loop {
        let command = if !active {
            let deadline = transfer.lock().ok().and_then(|t| t.receive_deadline());
            if let Some(deadline) = deadline {
                match commands.recv_deadline(deadline) {
                    Err(RecvTimeoutError::Timeout) => {
                        let expired = transfer.lock().ok().and_then(|mut t| t.expire(Instant::now()));
                        if let Some(mut out) = expired { deliver(&mut out); }
                        continue;
                    }
                    result => result.ok(),
                }
            } else {
                commands.recv().ok()
            }
        } else if writer.len() > PUMP_QUEUE {
            match commands.recv_timeout(Duration::from_millis(2)) {
                Err(RecvTimeoutError::Timeout) => continue,
                result => result.ok(),
            }
        } else {
            match commands.try_recv() {
                Err(TryRecvError::Empty) => {
                    let bytes = transfer.lock().ok().and_then(|mut t| t.poll(&mut status));
                    if let Some(bytes) = bytes {
                        if writer.send(Out::Transfer(bytes)).is_err() { break; }
                    } else { active = false; }
                    if status.note == Some(Note::Ended) {
                        active = false;
                        deliver(&mut status);
                        status.clear();
                    }
                    continue;
                }
                result => result.ok(),
            }
        };
        let Some(command) = command else { break };
        let mut out = {
            let Ok(mut transfer) = transfer.lock() else { break };
            match command {
                Pump::Advance => { active = true; continue; }
                Pump::SendFiles(files) => transfer.send_files(&files),
                Pump::Accept => transfer.accept(),
                Pump::Cancel => transfer.cancel(),
                Pump::Disconnect => { transfer.cancel(); break; }
            }
        };
        active |= out.pump;
        if out.note == Some(Note::Ended) { active = false; }
        deliver(&mut out);
    }
}

pub struct Start {
    pub log: crate::session_log::Log,
    pub log_job: Option<aster_core::logging::Job>,
    pub flow: OutputFlow,
    pub raw_output: RawOutput,
    pub window: WindowId,
    pub pane: PaneId,
    pub downloads: PathBuf,
    pub exits: Sender<Exit>,
    pub notes: Sender<TransferNote>,
}

impl Session {
    pub fn move_output(&self, flow: OutputFlow) { *self.ctx.flow.lock().unwrap() = flow; }

    pub fn start(start: Start, spawned: Spawned, terminal: Shared) -> Session {
        static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        let Start { window, pane, downloads, exits, notes, flow, raw_output, log, log_job } = start;
        let wake = flow.wake.clone();
        let Spawned { pty, mut reader, mut writer, mut raw, wait } = spawned;
        if log_job.is_some() { log.set(log_job, pty.pid()); }
        terminal.lock().set_transport_repaints(pty.repaints_on_resize());
        let (tx, rx) = unbounded::<Out>();
        let (pump_tx, pump_rx) = unbounded();
        let transfer = Arc::new(Mutex::new(Transfer::new(downloads)));
        let incoming = transfer.clone();
        let advance = pump_tx.clone();
        let ctx = Ctx { window, pane, id, terminal, writer: tx.clone(), notes, flow: Arc::new(Mutex::new(flow)), raw_output, log };
        let reading = ctx.clone();
        std::thread::Builder::new()
            .name(format!("aster-pty-read-{pane}"))
            .spawn(move || {
                let mut buf = vec![0u8; 64 * 1024];
                let mut out = Outcome::default();
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            match incoming.lock() {
                                Ok(mut t) => t.input_into(&buf[..n], &mut out),
                                Err(_) => out.passthrough(&buf[..n]),
                            }
                            let pump = out.pump;
                            reading.deliver(&mut out, true);
                            if pump { let _ = advance.send(Pump::Advance); }
                        }
                    }
                }
                reading.log.finish();
            })
            .expect("pty reader thread");
        let worker = ctx.clone();
        std::thread::Builder::new()
            .name(format!("aster-zmodem-{pane}"))
            .spawn(move || pump_transfers(pump_rx, &transfer, &worker.writer, |out| worker.deliver(out, false)))
            .expect("transfer pump thread");
        let protected_write = pty.protected_writer();
        let can_type_secret = pty.host_session_id().is_none() || protected_write.is_some();
        let protected_terminal = ctx.terminal.clone();
        std::thread::Builder::new()
            .name(format!("aster-pty-write-{pane}"))
            .spawn(move || {
                for out in rx {
                    let (target, bytes): (&mut Box<dyn Write + Send>, Vec<u8>) = match out {
                        Out::Protected(bytes) => {
                            protected_terminal.lock().protect_input(&bytes);
                            if let Some(send) = &protected_write {
                                if send(bytes).is_err() { break; }
                                continue;
                            }
                            (&mut writer, bytes)
                        }
                        Out::Paste(job) => {
                            if job.send(&mut writer).is_err() { break; }
                            continue;
                        }
                        Out::Keys(bytes) => (&mut writer, bytes),
                        Out::Transfer(bytes) => (raw.as_mut().unwrap_or(&mut writer), bytes),
                    };
                    if target.write_all(&bytes).and_then(|_| target.flush()).is_err() {
                        break;
                    }
                }
            })
            .expect("pty writer thread");
        std::thread::Builder::new()
            .name(format!("aster-pty-wait-{pane}"))
            .spawn(move || {
                let code = wait();
                let _ = exits.send((window, pane, id, code));
                wake();
            })
            .expect("pty wait thread");
        Session { pty, writer: tx, ctx, pump: pump_tx, can_type_secret }
    }

    pub fn id(&self) -> u64 { self.ctx.id }

    pub fn set_log(&self, job: Option<aster_core::logging::Job>) { self.ctx.log.set(job, self.pty.pid()); }

    pub fn log_mask(&self, patterns: Option<Arc<aster_core::secret_mask::Patterns>>) { self.ctx.log.mask(patterns); }

    pub fn apply_environment(&self, env: crate::environment_set::Prepared, failed: impl FnOnce() + Send + 'static) -> bool {
        if env.reads.is_empty() { return self.writer.send(Out::Keys(env.command.into_bytes())).is_ok(); }
        if !self.can_type_secret { return false; }
        let terminal = self.ctx.terminal.clone();
        let writer = self.writer.clone();
        std::thread::Builder::new().name("aster-env-input".into()).spawn(move || {
            if writer.send(Out::Keys(env.command.into_bytes())).is_err() { return failed(); }
            for (marker, value) in env.reads {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                loop {
                    let line = terminal.lock().prompt_line().0;
                    if line.trim().trim_end_matches(':') == marker { break; }
                    if std::time::Instant::now() >= deadline { return failed(); }
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
                let mut bytes = value.into_bytes();
                bytes.push(b'\r');
                if writer.send(Out::Protected(bytes)).is_err() { return failed(); }
            }
        }).is_ok()
    }

    pub fn fill_secret(&self, expected: u64, secret: String) -> bool {
        self.id() == expected && self.type_secret(secret, true)
    }

    pub fn type_secret(&self, value: String, enter: bool) -> bool {
        if !self.can_type_secret { return false; }
        let mut bytes = value.into_bytes();
        if enter { bytes.push(b'\r'); }
        self.writer.send(Out::Protected(bytes)).is_ok()
    }

    pub fn input(&self, input: SessionInput) {
        let out = match input { SessionInput::Paste(job) => Out::Paste(job), SessionInput::Keys(bytes) => Out::Keys(bytes) };
        let _ = self.writer.send(out);
    }

    pub fn write(&self, bytes: Vec<u8>) {
        let _ = self.writer.send(Out::Keys(bytes));
    }

    pub fn send_files(&self, files: Vec<PathBuf>) {
        let _ = self.pump.send(Pump::SendFiles(files));
    }

    pub fn accept_transfer(&self) {
        let _ = self.pump.send(Pump::Accept);
    }

    pub fn cancel_transfer(&self) {
        let _ = self.pump.send(Pump::Cancel);
    }

    pub fn abandon_transfer(&self) {
        let _ = self.pump.send(Pump::Disconnect);
    }
}

#[cfg(test)]
#[path = "../test/session.rs"]
mod tests;
