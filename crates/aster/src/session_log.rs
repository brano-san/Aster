use aster_core::logging::{Job, Mode, Settings};
use aster_core::secret_mask::{Patterns, PemState};
use crossbeam_channel::{bounded, Receiver, RecvTimeoutError, Sender};
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const LIMIT: usize = 1024 * 1024;
static NEXT: AtomicU64 = AtomicU64::new(1);
type Worker = (std::sync::Weak<Mutex<State>>, JoinHandle<()>);
static WORKERS: Mutex<Option<Vec<Worker>>> = Mutex::new(Some(Vec::new()));
static PANES: Mutex<std::collections::BTreeSet<u64>> = Mutex::new(std::collections::BTreeSet::new());

struct Recording(u64);

impl Drop for Recording {
    fn drop(&mut self) { PANES.lock().unwrap().remove(&self.0); }
}

pub type Status = Arc<dyn Fn(u64, bool, Option<String>) + Send + Sync>;

enum Message { Data(Vec<u8>), Mask(Option<Arc<Patterns>>) }

struct Writer {
    tx: Sender<Message>,
    overflow: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    writer: Option<Writer>,
    running: Option<u64>,
    closed: bool,
}

#[derive(Clone)]
pub struct Log {
    pane: u64,
    state: Arc<Mutex<State>>,
    directory: Option<PathBuf>,
    status: Status,
}

impl Log {
    #[cfg(test)]
    pub fn new(directory: Option<PathBuf>, status: Status) -> Self {
        Self::for_pane(NEXT.fetch_add(1, Ordering::Relaxed), directory, status)
    }

    pub fn for_pane(pane: u64, directory: Option<PathBuf>, status: Status) -> Self {
        Self { pane, state: Default::default(), directory, status }
    }

    pub fn set(&self, job: Option<Job>, pid: u32) {
        let mut state = self.state.lock().unwrap();
        if state.closed { return; }
        let Some(job) = job else {
            state.writer = None;
            return;
        };
        if state.writer.as_ref().is_some_and(|w| !w.overflow.load(Ordering::Acquire)) { return; }
        if let Some(serial) = state.running {
            drop(state);
            (self.status)(serial, false, Some(aster_core::i18n::t("Please wait…").to_owned()));
            return;
        }
        let mut registry = WORKERS.lock().unwrap();
        let Some(workers) = registry.as_mut() else { return };
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        if !PANES.lock().unwrap().insert(self.pane) {
            drop(registry);
            drop(state);
            (self.status)(serial, false, Some(aster_core::i18n::t("Please wait…").to_owned()));
            return;
        }
        let recording = Recording(self.pane);
        let (tx, rx) = bounded(512);
        let status = self.status.clone();
        let folder = self.directory.clone();
        let overflow = Arc::new(AtomicBool::new(false));
        let failed = overflow.clone();
        let owner = Arc::downgrade(&self.state);
        let handle = std::thread::Builder::new().name("aster-session-log".into()).spawn(move || {
            let result = run(job, folder.as_deref(), pid, rx, &failed, || status(serial, true, None));
            drop(recording);
            failed.store(true, Ordering::Release);
            if let Some(owner) = owner.upgrade() {
                let mut state = owner.lock().unwrap();
                state.writer = None;
                state.running = None;
            }
            status(serial, false, result.err().map(|e| e.to_string()));
        });
        match handle {
            Ok(handle) => {
                workers.retain(|(_, handle)| !handle.is_finished());
                workers.push((Arc::downgrade(&self.state), handle));
                state.running = Some(serial);
                state.writer = Some(Writer { tx, overflow });
            }
            Err(error) => {
                drop(registry);
                drop(state);
                (self.status)(serial, false, Some(error.to_string()));
            }
        }
    }

    fn send(&self, make: impl FnOnce() -> Message) {
        let mut state = self.state.lock().unwrap();
        if let Some(writer) = &state.writer {
            if writer.tx.try_send(make()).is_err() {
                writer.overflow.store(true, Ordering::Release);
                state.writer = None;
            }
        }
    }

    pub fn record(&self, clean: &[u8]) {
        if !clean.is_empty() { self.send(|| Message::Data(clean.to_vec())); }
    }

    pub fn mask(&self, patterns: Option<Arc<Patterns>>) { self.send(|| Message::Mask(patterns)); }

    pub fn finish(&self) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        state.writer = None;
    }
}

fn stop_recording(worker: &std::sync::Weak<Mutex<State>>) {
    if let Some(state) = worker.upgrade() {
        let mut state = state.lock().unwrap();
        state.closed = true;
        state.writer = None;
    }
}

pub fn shutdown() {
    let workers = WORKERS.lock().unwrap().take().unwrap_or_default();
    for (worker, _) in &workers { stop_recording(worker); }
    for (_, handle) in workers { let _ = handle.join(); }
}

fn flush_deadline(now: Instant, pending: bool) -> Option<Instant> {
    pending.then(|| now + Duration::from_secs(1))
}

fn run(job: Job, base: Option<&Path>, pid: u32, rx: Receiver<Message>, failed: &AtomicBool, opened: impl FnOnce()) -> io::Result<()> {
    let dir = directory(&job.settings, base)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let name = file_name(&job.settings.file_name, &job.profile, &job.host, now, pid)?;
    std::fs::create_dir_all(&dir)?;
    let out = BufWriter::new(create(&dir, &name)?);
    let mut stream = Stream::new(job.settings.mode, job.patterns);
    stream.begin(job.pem, job.begun);
    opened();
    write_messages(stream, out, Instant::now, |next| match next {
        Some(at) => rx.recv_deadline(at),
        None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
    })?;
    if failed.load(Ordering::Acquire) { return Err(io::Error::other("session log queue is full")); }
    Ok(())
}

fn write_messages(mut stream: Stream, mut out: BufWriter<impl Write>, clock: impl Fn() -> Instant,
                  mut receive: impl FnMut(Option<Instant>) -> Result<Message, RecvTimeoutError>) -> io::Result<()> {
    let mut next = None;
    loop {
        match receive(next) {
            Ok(Message::Data(bytes)) => stream.feed(&bytes, &mut out)?,
            Ok(Message::Mask(patterns)) => stream.set_mask(patterns),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let now = clock();
        if next.is_some_and(|at| now >= at) {
            out.flush()?;
            next = None;
        }
        if next.is_none() || out.buffer().is_empty() {
            next = flush_deadline(now, !out.buffer().is_empty());
        }
    }
    stream.finish(&mut out)?;
    out.flush()
}

pub fn directory(settings: &Settings, base: Option<&Path>) -> io::Result<PathBuf> {
    let dir = Path::new(&settings.folder);
    if dir.is_absolute() { return Ok(dir.into()); }
    let base = base.ok_or_else(|| io::Error::other("data directory unavailable"))?;
    Ok(base.join(if settings.folder.is_empty() { Path::new("logs") } else { dir }))
}

pub fn file_name(template: &str, profile: &str, host: &str, seconds: u64, pid: u32) -> io::Result<String> {
    use aster_platform::Platform;
    #[cfg(windows)]
    use aster_platform_windows::Windows as Native;
    #[cfg(target_os = "linux")]
    use aster_platform_linux::Linux as Native;
    file_name_at(template, profile, host, seconds, pid, Native::local_datetime(seconds))
}

fn file_name_at(template: &str, profile: &str, host: &str, seconds: u64, pid: u32, local: Option<[u16; 6]>) -> io::Result<String> {
    let valid = |c: char| !c.is_control() && !r#"<>:"/\|?*"#.contains(c);
    let safe = |s: &str| s.chars().map(|c| if valid(c) { c } else { '_' }).collect::<String>();
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid log file name template");
    if !template.chars().all(valid) { return Err(invalid()); }
    let mut rest = template;
    let mut out = String::new();
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let (key, tail) = rest[at..].strip_prefix('{').and_then(|s| s.split_once('}')).ok_or_else(invalid)?;
        out.push_str(&match key {
            "profile" => safe(profile), "host" => safe(host), "pid" => pid.to_string(),
            "date" => local.map_or_else(|| aster_core::sync::date(seconds), |[y, m, d, ..]| format!("{y:04}-{m:02}-{d:02}")),
            "time" => local.map_or_else(|| format!("{:02}{:02}{:02}", seconds / 3600 % 24, seconds / 60 % 60, seconds % 60),
                |[.., h, m, s]| format!("{h:02}{m:02}{s:02}")),
            _ => return Err(invalid()),
        });
        rest = tail;
    }
    out.push_str(rest);
    if out.trim_end_matches([' ', '.']).is_empty() || out.ends_with([' ', '.']) { return Err(invalid()); }
    Ok(out)
}

fn create(dir: &Path, name: &str) -> io::Result<File> {
    use aster_platform::Platform;
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let extension = path.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
    for index in 0..10000 {
        let path = if index == 0 { dir.join(name) } else { dir.join(format!("{stem} ({index}){extension}")) };
        match crate::Native::create_private_log(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            result => return result,
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "could not reserve a session log name"))
}

#[derive(Clone, Copy, Default)]
enum Escape { #[default] Text, Start, Intermediate, Csi, String, Terminator }

fn display_line(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    let text = String::from_utf8_lossy(bytes);
    if !bytes.iter().any(|b| matches!(b, 0 | 8)) { return text; }
    let mut cells = Vec::new();
    let mut pos = 0usize;
    for ch in text.chars() {
        match ch {
            '\0' => cells.truncate(pos),
            '\u{8}' => pos = pos.saturating_sub(1),
            ch => {
                if pos == cells.len() { cells.push(ch); } else { cells[pos] = ch; }
                pos += 1;
            }
        }
    }
    #[cfg(test)]
    tests::track(cells.capacity() * size_of::<char>());
    let line: String = cells.into_iter().collect();
    #[cfg(test)]
    tests::track(line.capacity());
    std::borrow::Cow::Owned(line)
}

fn raw_line(bytes: &[u8]) -> (std::borrow::Cow<'_, str>, Vec<usize>) {
    if let Ok(text) = std::str::from_utf8(bytes) { return (std::borrow::Cow::Borrowed(text), Vec::new()); }
    let mut line = String::new();
    let mut offsets = Vec::new();
    for chunk in bytes.utf8_chunks() {
        let start = offsets.last().copied().unwrap_or(0);
        if offsets.is_empty() { offsets.push(0); }
        line.push_str(chunk.valid());
        offsets.extend((start+1)..=(start+chunk.valid().len()));
        if !chunk.invalid().is_empty() {
            let end = start + chunk.valid().len();
            line.push('\u{fffd}');
            offsets.extend([end, end, end + chunk.invalid().len()]);
        }
    }
    #[cfg(test)]
    tests::track(offsets.capacity() * size_of::<usize>() + line.capacity());
    (std::borrow::Cow::Owned(line), offsets)
}

struct Stream {
    mode: Mode,
    mask: Option<Arc<Patterns>>,
    line_mask: Option<Arc<Patterns>>,
    pem: PemState,
    escape: Escape,
    csi: Vec<u8>,
    alternate: bool,
    carriage_return: bool,
    line: Vec<u8>,
    written: usize,
    oversized: bool,
}

impl Stream {
    fn new(mode: Mode, mask: Option<Arc<Patterns>>) -> Self {
        Self { mode, line_mask: mask.clone(), mask, pem: Default::default(), escape: Escape::Text, line: Vec::new(), written: 0, oversized: false,
            csi: Vec::new(), alternate: false, carriage_return: false }
    }

    fn begin(&mut self, pem: PemState, begun: String) {
        self.pem = pem;
        self.written = begun.len();
        self.line = begun.into_bytes();
    }

    fn set_mask(&mut self, mask: Option<Arc<Patterns>>) {
        if mask.is_some() || self.line.is_empty() { self.line_mask.clone_from(&mask); }
        self.mask = mask;
    }

    fn feed(&mut self, bytes: &[u8], out: &mut impl Write) -> io::Result<()> {
        if self.mode == Mode::RawBytes && self.line_mask.is_none() { return self.pass(bytes, out); }
        for (index, &b) in bytes.iter().enumerate() {
            let mut b = b;
            if self.mode == Mode::PlainText {
                let alternate = self.alternate;
                let printable = self.plain_byte(b);
                if self.alternate && !alternate {
                    if !self.line.is_empty() || self.oversized {
                        self.commit(out)?;
                        out.write_all(b"\n")?;
                    }
                    out.write_all(b"[full-screen program output omitted]\n")?;
                }
                let Some(byte) = printable.filter(|_| !self.alternate) else { continue };
                b = byte;
                if b == b'\r' { self.carriage_return = true; continue; }
                if self.carriage_return && b != b'\n' {
                    if self.oversized { out.write_all(b"\n")?; self.oversized = false; }
                    self.line.clear();
                    self.written = 0;
                    self.carriage_return = false;
                }
            }
            if b == b'\n' {
                self.commit(out)?;
                out.write_all(b"\n")?;
                if self.mode == Mode::RawBytes && self.line_mask.is_none() { return self.pass(&bytes[index + 1..], out); }
            } else if !self.oversized {
                self.line.push(b);
                if self.line.len() == LIMIT {
                    self.commit(out)?;
                    out.write_all(b" [line truncated]")?;
                    self.oversized = true;
                }
            }
        }
        Ok(())
    }

    fn pass(&mut self, bytes: &[u8], out: &mut impl Write) -> io::Result<()> {
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            let body = part.strip_suffix(b"\n");
            let chunk = body.unwrap_or(part);
            self.oversized |= self.line.len() + chunk.len() >= LIMIT;
            if self.oversized { self.line.clear(); } else { self.line.extend_from_slice(chunk); }
            if body.is_some() {
                self.pem.follow(&self.line);
                self.line.clear();
                self.oversized = false;
            }
        }
        self.written = self.line.len();
        out.write_all(bytes)
    }

    fn plain_byte(&mut self, b: u8) -> Option<u8> {
        use Escape::*;
        self.escape = match (self.escape, b) {
            (Terminator, b'\\') | (String, 7) => Text,
            (String | Terminator, 27) => Terminator,
            (String | Terminator, _) => String,
            (_, 27) => Start,
            (Start, b'[') => { self.csi.clear(); Csi }
            (Start, b']' | b'P' | b'^' | b'_' | b'X') => String,
            (Start | Intermediate, 32..=47) => Intermediate,
            (Start | Intermediate, _) => Text,
            (Csi, 64..=126) => {
                if matches!(b, b'h' | b'l') && self.csi.strip_prefix(b"?").is_some_and(|args|
                    args.split(|&v| v == b';').any(|mode| matches!(mode, b"47" | b"1047" | b"1049"))) {
                    self.alternate = b == b'h';
                }
                if b == b'K' && matches!(self.csi.as_slice(), b"" | b"0") {
                    self.escape = Text;
                    return Some(0);
                }
                Text
            }
            (Csi, _) => { if self.csi.len() < 64 { self.csi.push(b); } Csi }
            (Text, _) => return (b >= 32 && b != 127 || matches!(b, b'\n' | b'\r' | b'\t' | 8)).then_some(b),
        };
        None
    }

    fn commit(&mut self, out: &mut impl Write) -> io::Result<()> {
        self.oversized = false;
        self.carriage_return = false;
        let plain = self.mode == Mode::PlainText;
        let (line, offsets) = if plain { (display_line(&self.line), Vec::new()) } else { raw_line(&self.line) };
        let bytes = if plain { line.as_bytes() } else { &self.line };
        let mut last = self.line[..self.written].iter().zip(bytes).take_while(|(before, now)| before == now).count();
        while plain && !line.is_char_boundary(last) { last -= 1; }
        let mut added = PemState::default();
        if last != 0 { added.follow(&bytes[last..]); }
        if let Some(mask) = &self.line_mask {
            let offset = |index: usize| if offsets.is_empty() { index } else { offsets[index] };
            let mut result = Ok(());
            mask.visit_stream_spans(&line, &mut self.pem, |span| {
                let (start, end) = (offset(span.start), offset(span.end));
                if result.is_err() || end <= last { return; }
                result = out.write_all(&bytes[last..start.max(last)]).and_then(|_| out.write_all(b"[redacted]"));
                last = end;
            });
            result?;
        } else { self.pem.follow(bytes); }
        if added != PemState::default() { self.pem = added; }
        out.write_all(&bytes[last..])?;
        drop(line);
        self.line.clear();
        self.written = 0;
        self.line_mask.clone_from(&self.mask);
        Ok(())
    }

    fn finish(&mut self, out: &mut impl Write) -> io::Result<()> { self.commit(out) }
}

#[cfg(test)]
#[path = "../test/session_log.rs"]
mod tests;
