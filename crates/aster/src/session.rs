use crate::transfer_order::Transfers;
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
    signal: Option<crate::extension_output::Signal>,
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

fn suffix(parts: &[&[u8]], limit: usize) -> Vec<u8> {
    let total: usize = parts.iter().map(|p| p.len()).sum();
    let mut skip = total.saturating_sub(limit);
    let mut bytes = Vec::with_capacity(total - skip);
    for part in parts {
        let removed = skip.min(part.len());
        bytes.extend_from_slice(&part[removed..]);
        skip -= removed;
    }
    bytes
}

impl RawRing {
    pub fn end(&self) -> u64 { self.stream_end }

    pub fn since(&self, start: u64, limit: usize) -> (Vec<u8>, u64) {
        let requested = self.stream_end.saturating_sub(start);
        let count = requested.min(limit.min(RAW_LIMIT) as u64);
        if self.tails.is_empty() {
            let (head, tail) = self.output.bytes.as_slices();
            let bytes = suffix(&[head, tail], count as usize);
            let skipped = requested - bytes.len() as u64;
            return (bytes, skipped);
        }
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
        #[cfg(test)]
        tests::REVERSED.with(|n| n.set(n.get() + bytes.len()));
        bytes.reverse();
        let skipped = requested - bytes.len() as u64;
        (bytes, skipped)
    }

    fn prune_tails(&mut self) {
        let first = self.stream_end.saturating_sub(RAW_LIMIT as u64);
        while self.tails.front().is_some_and(|tail| tail.end() <= first) { self.tails.pop_front(); }
    }

    pub fn set_signal(&mut self, signal: Option<crate::extension_output::Signal>) { self.signal = signal; }

    pub fn publish_at(&self) -> Option<Instant> {
        self.idle_since.filter(|_| self.published < self.pending.len()).map(|t| t + Duration::from_millis(200))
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
        if let Some(signal) = self.signal.as_ref().filter(|_| !bytes.is_empty() || !self.pending.is_empty()) { signal.notify(); }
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
        let bytes = suffix(&[head, tail, &ring.pending], RAW_LIMIT);
        #[cfg(test)]
        tests::SNAPSHOT_COPIES.set(bytes.len());
        bytes
    }

    pub fn save(&self, pane: PaneId, downloads: impl FnOnce() -> Option<PathBuf> + Send + 'static, terminal: Shared, wake: Wake, mask: OutputMask) {
        let bytes = self.snapshot();
        save_output(pane, downloads, terminal, wake, move || Ok(OutputFile::raw(bytes, mask)));
    }
}

type OutputMask = Option<Arc<aster_core::secret_mask::Patterns>>;

#[derive(Clone, Default)]
pub struct Exports(Arc<Mutex<std::collections::HashSet<PaneId>>>);

struct ExportSlot(Exports, PaneId);

impl Drop for ExportSlot {
    fn drop(&mut self) { self.0.release(self.1); }
}

impl Exports {
    fn reserve(&self, pane: PaneId) -> Option<ExportSlot> {
        let mut active = self.0.lock().unwrap();
        (active.len() < 4 && active.insert(pane)).then(|| ExportSlot(self.clone(), pane))
    }

    fn release(&self, pane: PaneId) { self.0.lock().unwrap().remove(&pane); }

    pub fn save(&self, pane: PaneId, output: OutputFile, downloads: impl FnOnce() -> Option<PathBuf> + Send + 'static, terminal: Shared, wake: Wake) -> bool {
        let Some(slot) = self.reserve(pane) else { return false };
        output.save(pane, downloads, terminal, Arc::new(move || {
            let _slot = &slot;
            wake();
        }));
        true
    }
}

pub enum OutputFile {
    Raw(Vec<u8>),
    Buffer(String),
    Archived(String, aster_vt::archive::Snapshot, Option<Arc<aster_core::secret_mask::Patterns>>),
    State(String),
    Fixture(Vec<u8>),
}

fn write_masked(mask: &aster_core::secret_mask::Patterns, reader: impl Read, file: impl Write) -> io::Result<()> {
    let mut output = io::BufWriter::with_capacity(64 * 1024, file);
    mask.write_redacted(io::BufReader::new(reader), &mut output)?;
    output.flush()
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
                        Some(mask) => write_masked(mask, reader, &mut file),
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
    exit: Wake,
    #[cfg(test)]
    draining: Option<Wake>,
    drawn: Arc<Mutex<Instant>>,
    cannot_draw: Arc<AtomicBool>,
}

impl OutputFlow {
    pub fn for_window(id: WindowId, waker: impl aster_platform::Waker) -> Self {
        let route = waker.clone();
        let mut flow = Self::new(move || route.wake_window(id));
        flow.exit = Arc::new(move || waker.wake());
        flow
    }

    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (tx, rx) = bounded(1);
        let direct: Wake = Arc::new(wake);
        let notify = direct.clone();
        let worker = crate::worker::spawn("aster-output-wake", move || {
            let mut pacer = Pacer::default();
            while rx.recv().is_ok() {
                let delay = pacer.delay(Instant::now());
                if !delay.is_zero() {
                    std::thread::sleep(delay);
                    let _ = rx.try_recv();
                }
                pacer.woke(Instant::now());
                notify();
            }
        });
        let wake: Wake = match worker {
            Ok(()) => Arc::new(move || { let _ = tx.try_send(()); }),
            Err(error) => {
                tracing::warn!("output wake thread: {error}");
                direct
            }
        };
        Self { exit: wake.clone(), wake, #[cfg(test)] draining: None, drawn: Arc::new(Mutex::new(Instant::now())), cannot_draw: Default::default() }
    }

    #[cfg(test)]
    pub fn observe_delivery(&mut self, draining: Wake, output: Wake, exit: Wake) {
        self.draining = Some(draining);
        self.wake = output;
        self.exit = exit;
    }

    pub fn completion(&self) -> Wake { self.exit.clone() }

    pub fn set_drawable(&self, drawable: bool) { self.cannot_draw.store(!drawable, Ordering::Relaxed); }

    pub fn frame_drawn(&self) {
        *self.drawn.lock().unwrap() = Instant::now();
    }
}

pub struct Session {
    pub pty: Arc<dyn Pty>,
    writer: Sender<Out>,
    ctx: Ctx,
    pump: Arc<PumpWorker>,
    can_type_secret: bool,
    writable: Arc<AtomicBool>,
    pub file_owner: Option<Arc<AtomicU64>>,
    pub access_lease: Option<Sender<()>>,
    pub connection: Option<ConnectionNotice>,
    _lifetime: crate::pty_read::Lifetime,
}

#[derive(Clone, Default)]
pub struct ConnectionNotice(Arc<AtomicBool>);

impl ConnectionNotice {
    pub fn connected(&self) { self.0.store(true, Ordering::Release); }
    pub fn take(&self) -> bool { self.0.swap(false, Ordering::AcqRel) }
}

pub enum SessionInput {
    Keys(Vec<u8>),
    Paste(aster_core::paste_stream::PasteJob),
}

use crate::session_writer::{Out, Prompts, Writer};

enum Pump {
    Recheck,
    Advance,
    SendFiles(Vec<PathBuf>),
    Accept,
    Cancel,
    Disconnect,
}

pub type Exit = (WindowId, PaneId, u64, Option<u32>);
pub enum SessionEvent {
    Transfer(Note),
    InputFailed(io::ErrorKind),
}

pub type SessionNote = (WindowId, PaneId, u64, SessionEvent);

#[derive(Clone)]
struct Ctx {
    window: WindowId,
    pane: PaneId,
    id: u64,
    terminal: Shared,
    writer: Sender<Out>,
    notes: Sender<SessionNote>,
    prompts: Arc<Prompts>,
    flow: Arc<Mutex<OutputFlow>>,
    raw_output: RawOutput,
    log: crate::session_log::Log,
}

struct DiagnosticSlice<'a> {
    input: &'a [u8],
    borrowed: usize,
    filtered: Option<Vec<u8>>,
    tail: Option<Vec<u8>>,
}

impl<'a> DiagnosticSlice<'a> {
    fn new(input: &'a [u8]) -> Self {
        Self { input, borrowed: 0, filtered: None, tail: None }
    }

    fn append(&mut self, clean: &[u8], tail: Vec<u8>) {
        self.tail = Some(tail);
        if clean.is_empty() { return; }
        if self.filtered.is_none() && self.input[self.borrowed..].as_ptr() == clean.as_ptr() && clean.len() <= self.input.len() - self.borrowed {
            self.borrowed += clean.len();
        } else {
            let bytes = self.filtered.get_or_insert_with(|| {
                let mut bytes = Vec::with_capacity(self.input.len());
                bytes.extend_from_slice(&self.input[..self.borrowed]);
                bytes
            });
            bytes.extend_from_slice(clean);
        }
    }
}

impl Ctx {
    fn deliver_slice(&self, bytes: &[u8], record: bool, reader: bool) {
        for slice in bytes.chunks(FEED_SLICE) {
            let mut diagnostic = DiagnosticSlice::new(slice);
            aster_vt::Terminal::feed_shared(&self.terminal, slice, |clean, tail| diagnostic.append(clean, tail));
            if let Some(tail) = diagnostic.tail {
                let clean = diagnostic.filtered.as_deref().unwrap_or(&slice[..diagnostic.borrowed]);
                if record { self.log.record(clean); }
                self.raw_output.record_slice(clean, tail, record);
            }
            if reader { self.prompts.output(); }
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

    fn deliver(&self, out: &mut Outcome, reader: bool) {
        let raw = out.raw.clone();
        for (bytes, record) in [(&out.terminal[..raw.start], false), (&out.terminal[raw.clone()], true), (&out.terminal[raw.end..], false)] {
            self.deliver_slice(bytes, record, reader);
        }
        for bytes in out.write.drain(..) {
            self.prompts.cancel();
            let _ = self.writer.send(Out::Transfer(bytes));
        }
        if let Some(note) = out.note {
            let _ = self.notes.send((self.window, self.pane, self.id, SessionEvent::Transfer(note)));
            (self.flow.lock().unwrap().wake)();
        }
        out.clear();
    }
}

const PUMP_IDLE: Duration = Duration::from_secs(30);

struct PumpWorker {
    commands: Mutex<Option<Sender<Pump>>>,
    transfer: Arc<Transfers>,
    ctx: Ctx,
}

fn start_pump(transfer: Arc<Transfers>, ctx: Ctx) -> Arc<PumpWorker> {
    Arc::new(PumpWorker { commands: Mutex::new(None), transfer, ctx })
}

impl PumpWorker {
    fn send(self: &Arc<Self>, message: Pump) -> bool {
        let mut current = self.commands.lock().unwrap();
        if let Some(tx) = current.as_ref() { return tx.send(message).is_ok(); }
        if matches!(message, Pump::Disconnect) { return true; }
        let (tx, rx) = unbounded();
        let weak = Arc::downgrade(self);
        let transfer = self.transfer.clone();
        let worker = self.ctx.clone();
        let result = std::thread::Builder::new().name(format!("aster-zmodem-{}", worker.pane)).spawn(move || {
            pump_transfers(rx, &transfer, &worker.writer, |out| worker.deliver(out, false), |commands| {
                weak.upgrade().is_none_or(|pump| pump.retire(commands))
            });
        });
        if let Err(error) = result {
            tracing::error!("transfer worker: {error}");
            return false;
        }
        #[cfg(test)]
        tests::PUMP_STARTS.with(|n| n.set(n.get() + 1));
        let sent = tx.send(message).is_ok();
        *current = Some(tx);
        sent
    }

    fn retire(&self, commands: &crossbeam_channel::Receiver<Pump>) -> bool {
        let mut current = self.commands.lock().unwrap();
        if !commands.is_empty() { return false; }
        current.take();
        true
    }
}

fn pump_transfers(commands: crossbeam_channel::Receiver<Pump>, transfer: &Transfers, writer: &Sender<Out>, deliver: impl Fn(&mut Outcome), retire: impl Fn(&crossbeam_channel::Receiver<Pump>) -> bool) {
    use crossbeam_channel::{RecvTimeoutError, TryRecvError};
    let mut active = false;
    let mut draining: Option<crossbeam_channel::Receiver<Instant>> = None;
    let mut confirmation: Option<crossbeam_channel::Receiver<Instant>> = None;
    let mut status = Outcome::default();
    let cancel = || {
        let mut turn = transfer.turn();
        let mut out = turn.cancel();
        let _delivery = turn.delivery();
        deliver(&mut out);
    };
    loop {
        let command = if let Some(sent) = &confirmation {
            crossbeam_channel::select_biased! {
                recv(sent) -> result => {
                    confirmation = None;
                    let mut turn = transfer.turn();
                    if turn.waiting_for_receiver() {
                        match result {
                            Ok(when) => turn.control_written(when),
                            Err(_) => {
                                let mut out = turn.cancel();
                                let _delivery = turn.delivery();
                                deliver(&mut out);
                            }
                        }
                    }
                    continue;
                }
                recv(commands) -> result => result.ok(),
            }
        } else if !active {
            let (deadline, busy) = {
                let turn = transfer.turn();
                (turn.receive_deadline(), turn.active())
            };
            if let Some(deadline) = deadline {
                match commands.recv_deadline(deadline) {
                    Err(RecvTimeoutError::Timeout) => {
                        let mut turn = transfer.turn();
                        let expired = turn.expire(Instant::now());
                        if let Some(mut out) = expired {
                            let _delivery = turn.delivery();
                            deliver(&mut out);
                        }
                        continue;
                    }
                    result => result.ok(),
                }
            } else if busy {
                commands.recv().ok()
            } else {
                match commands.recv_timeout(PUMP_IDLE) {
                    Err(RecvTimeoutError::Timeout) if retire(&commands) => break,
                    Err(RecvTimeoutError::Timeout) => continue,
                    result => result.ok(),
                }
            }
        } else if let Some(space) = &draining {
            crossbeam_channel::select_biased! {
                recv(commands) -> result => result.ok(),
                recv(space) -> result => {
                    if result.is_err() { cancel(); break; }
                    draining = None;
                    continue;
                }
            }
        } else {
            match commands.try_recv() {
                Err(TryRecvError::Empty) if writer.len() > PUMP_QUEUE => {
                    let (ready, sent) = bounded(1);
                    if writer.send(Out::ConfirmTransfer(ready)).is_err() {
                        cancel();
                        break;
                    }
                    draining = Some(sent);
                    continue;
                }
                Err(TryRecvError::Empty) => {
                    let mut turn = transfer.turn();
                    let bytes = turn.poll(&mut status);
                    let waiting = turn.waiting_for_receiver();
                    let delivery = turn.delivery();
                    if let Some(bytes) = bytes {
                        if writer.send(Out::Transfer(bytes)).is_err() {
                            drop(delivery);
                            cancel();
                            break;
                        }
                    } else {
                        active = false;
                        if waiting {
                            let (ready, sent) = bounded(1);
                            if writer.send(Out::ConfirmTransfer(ready)).is_err() {
                                drop(delivery);
                                cancel();
                                break;
                            }
                            confirmation = Some(sent);
                        }
                    }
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
        let mut turn = transfer.turn();
        if !turn.waiting_for_receiver() || matches!(command, Pump::Cancel | Pump::Disconnect) {
            confirmation = None;
        }
        let mut out = match command {
            Pump::Recheck => continue,
            Pump::Advance => { active = true; continue; }
            Pump::SendFiles(files) => turn.send_files(&files),
            Pump::Accept => turn.accept(),
            Pump::Cancel => turn.cancel(),
            Pump::Disconnect => { turn.cancel(); break; }
        };
        active |= out.pump;
        if out.note == Some(Note::Ended) { active = false; draining = None; }
        let _delivery = turn.delivery();
        deliver(&mut out);
    }
}

fn finish_output(
    drained: crossbeam_channel::Receiver<()>,
    cancelled: crossbeam_channel::Receiver<()>,
    timeout: Option<Duration>,
    stopped: &crate::pty_read::Stop,
    #[cfg(test)] draining: Option<Wake>,
) -> bool {
    #[cfg(test)]
    if let Some(waiting) = draining { waiting(); }
    let deadline = timeout.map_or_else(crossbeam_channel::never, crossbeam_channel::after);
    let publish = crossbeam_channel::select! {
        recv(drained) -> _ => true,
        recv(cancelled) -> _ => false,
        recv(deadline) -> _ => true,
    };
    stopped.cancel();
    drop(stopped.publishing.lock().unwrap());
    publish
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
    pub notes: Sender<SessionNote>,
}

impl Session {
    pub fn move_output(&self, flow: OutputFlow) { *self.ctx.flow.lock().unwrap() = flow; }

    pub fn try_start(start: Start, spawned: Spawned, terminal: Shared) -> Result<Self, (io::Error, Box<Spawned>)> {
        let pane = start.pane;
        let prepare = || -> io::Result<_> {
            use crate::worker::Worker;
            Ok((
                Worker::prepare(format!("aster-pty-read-{pane}"))?,
                Worker::prepare(format!("aster-pty-write-{pane}"))?,
                Worker::prepare(format!("aster-pty-wait-{pane}"))?,
            ))
        };
        let (read_worker, write_worker, wait_worker) = match prepare() {
            Ok(workers) => workers,
            Err(error) => return Err((error, Box::new(spawned))),
        };
        static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        let Start { window, pane, downloads, exits, notes, flow, raw_output, log, log_job } = start;
        let wake = flow.exit.clone();
        #[cfg(test)]
        let draining = flow.draining.clone();
        let Spawned { pty, mut reader, writer, raw, wait } = spawned;
        if log_job.is_some() { log.set(log_job, pty.pid()); }
        terminal.lock().set_transport_repaints(pty.repaints_on_resize());
        let (tx, rx) = unbounded::<Out>();
        let transfer = Arc::new(Transfers::new(Transfer::new(downloads)));
        let incoming = transfer.clone();
        let prompts = Prompts::new();
        let ctx = Ctx { prompts: prompts.clone(), window, pane, id, terminal, writer: tx.clone(), notes, flow: Arc::new(Mutex::new(flow)), raw_output, log };
        let pump_tx = start_pump(transfer, ctx.clone());
        let advance = pump_tx.clone();
        let reading = ctx.clone();
        let timeout = pty.output_may_stay_open().then_some(Duration::from_secs(2));
        let (lifetime, cancelled) = bounded(0);
        let (done, drained) = bounded(0);
        let pty: Arc<dyn Pty> = pty.into();
        let stopped = crate::pty_read::Stop::new(&pty);
        let lifetime = crate::pty_read::Lifetime { stop: stopped.clone(), _alive: lifetime };
        let finishing_log = ctx.log.clone();
        let closing = stopped.clone();
        read_worker.run(move || {
            let mut buf = vec![0u8; 64 * 1024];
            let mut out = Outcome::default();
            while closing.ready() {
                match reader.read(&mut buf) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let Some(mut turn) = incoming.turn_until(&closing.cancelled) else { break };
                        if closing.stopped() { break; }
                        let pending = turn.prefix_pending();
                        let plain = turn.input_into(&buf[..n], &mut out);
                        let prefix = !pending && turn.prefix_pending();
                        let pump = out.pump;
                        let recheck = prefix || out.note.is_some();
                        let delivery = turn.delivery();
                        let publishing = closing.publishing.lock().unwrap();
                        if closing.stopped() { break; }
                        if let Some(bytes) = plain {
                            reading.deliver_slice(bytes, true, true);
                        } else {
                            reading.deliver(&mut out, true);
                        }
                        drop(publishing);
                        drop(delivery);
                        let scheduled = if pump { advance.send(Pump::Advance) } else { !recheck || advance.send(Pump::Recheck) };
                        if !scheduled {
                            let Some(mut turn) = incoming.turn_until(&closing.cancelled) else { break };
                            turn.flush_prefix(&mut out);
                            let mut cancelled = turn.cancel();
                            let _delivery = turn.delivery();
                            let _publishing = closing.publishing.lock().unwrap();
                            if closing.stopped() { break; }
                            reading.deliver(&mut out, true);
                            reading.deliver(&mut cancelled, true);
                        }
                    }
                }
            }
            if !closing.stopped() {
                if let Some(mut turn) = incoming.turn_until(&closing.cancelled) {
                    turn.flush_prefix(&mut out);
                    let _delivery = turn.delivery();
                    let _publishing = closing.publishing.lock().unwrap();
                    if !closing.stopped() && !out.terminal.is_empty() { reading.deliver(&mut out, true); }
                }
            }
            reading.prompts.close();
            reading.log.finish();
            drop(done);
        });
        let protected_write = pty.protected_writer();
        let can_type_secret = pty.host_session_id().is_none() || protected_write.is_some();
        let batch_keys = pty.batch_keys();
        let mut output = Writer { prompts: prompts.clone(), writer, raw, protected: protected_write, terminal: ctx.terminal.clone() };
        let report = ctx.notes.clone();
        let wake_writer = ctx.flow.clone();
        let writable = Arc::new(AtomicBool::new(true));
        let accepting = writable.clone();
        write_worker.run(move || {
            let result = output.run(rx, batch_keys);
            accepting.store(false, Ordering::Release);
            if let Err(error) = result {
                let _ = report.send((window, pane, id, SessionEvent::InputFailed(error.kind())));
                (wake_writer.lock().unwrap().wake)();
            }
        });
        wait_worker.run(move || {
            let code = wait();
            prompts.close();
            let publish = finish_output(drained, cancelled, timeout, &stopped, #[cfg(test)] draining);
            finishing_log.finish();
            if !publish { return; }
            let _ = exits.send((window, pane, id, code));
            wake();
        });
        Ok(Session { file_owner: None, access_lease: None, connection: None, pty, writer: tx, ctx, pump: pump_tx, can_type_secret, writable, _lifetime: lifetime })
    }

    pub fn id(&self) -> u64 { self.ctx.id }

    pub fn set_log(&self, job: Option<aster_core::logging::Job>) { self.ctx.log.set(job, self.pty.pid()); }

    pub fn log_mask(&self, patterns: Option<Arc<aster_core::secret_mask::Patterns>>) { self.ctx.log.mask(patterns); }

    pub fn apply_environment(&self, env: crate::environment_set::Prepared, failed: impl FnOnce() + Send + 'static) -> bool {
        if !self.accepts_input() { return false; }
        if env.reads.is_empty() {
            return !self.ctx.prompts.cancel() && self.writer.send(Out::Keys(env.command.into_bytes())).is_ok();
        }
        if !self.can_type_secret || !self.pty.login_ready() || !self.ctx.prompts.reserve() { return false; }
        self.writer.send(Out::Environment(env, Box::new(failed))).is_ok()
    }

    pub fn close_input(&self) {
        self.writable.store(false, Ordering::Release);
        self.ctx.prompts.close();
    }

    pub fn fill_secret(&self, expected: u64, secret: String) -> bool {
        self.id() == expected && self.type_secret(secret, true)
    }

    pub fn type_secret(&self, value: String, enter: bool) -> bool {
        if !self.accepts_input() || !self.can_type_secret || self.ctx.prompts.cancel() { return false; }
        let mut bytes = value.into_bytes();
        if enter { bytes.push(b'\r'); }
        self.writer.send(Out::Protected(bytes)).is_ok()
    }

    pub fn accepts_input(&self) -> bool { self.writable.load(Ordering::Acquire) }

    pub fn serial_control(&self, control: Out) {
        let _ = self.writer.send(control);
    }

    pub fn input(&self, input: SessionInput) -> bool {
        if !self.accepts_input() { return false; }
        self.ctx.prompts.cancel();
        let out = match input { SessionInput::Paste(job) => Out::Paste(job), SessionInput::Keys(bytes) => Out::Keys(bytes) };
        self.writer.send(out).is_ok()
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
