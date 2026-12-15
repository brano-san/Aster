use aster_core::transfer_message::TransferMessage as Message;
use aster_proto::download::Collision;
use aster_ssh::download_target::{Destination, Target};
use aster_zmodem::frame::{detect, Detected};
use aster_zmodem::receive::{Receiver, RxEvent};
use aster_zmodem::send::{SendFile, Sender, Source, TxEvent};
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

const MAX_WAITING: usize = 64 * 1024;
const PREFIX_IDLE: Duration = Duration::from_millis(100);
const PREFIX: &[u8; 5] = b"**\x18B0";
const RECEIVE_IDLE: Duration = Duration::from_secs(15);
const STATUS_EVERY: Duration = Duration::from_millis(250);
const LINE_END: [&[u8]; 3] = [b"\r", b"\n\x8a", b"\x11"];
const GOODBYE: [&[u8]; 5] = [b"\r", b"\n\x8a", b"\x11", b"O", b"O"];
const CANCEL_TAIL: [&[u8]; 16] = [b"\x18\x08"; 16];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    AwaitingFiles,
    Incoming,
    Running,
    Ended,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub terminal: Vec<u8>,
    pub raw: std::ops::Range<usize>,
    pub write: Vec<Vec<u8>>,
    pub note: Option<Note>,
    pub pump: bool,
}

impl Outcome {
    pub fn clear(&mut self) {
        self.terminal.clear();
        self.raw = 0..0;
        self.write.clear();
        self.note = None;
        self.pump = false;
    }

    pub fn passthrough(&mut self, bytes: &[u8]) {
        if self.raw.end != self.terminal.len() { self.raw.start = self.terminal.len(); }
        self.raw.end = self.terminal.len() + bytes.len();
        self.terminal.extend_from_slice(bytes);
    }

    fn say(&mut self, message: Message) {
        let text = message.message();
        self.terminal.extend_from_slice(format!("\r\n\x1b[1m[{text}]\x1b[0m\r\n").as_bytes());
    }

    fn status(&mut self, text: &str) {
        self.terminal.extend_from_slice(format!("\r\x1b[K\x1b[2m[{text}]\x1b[0m").as_bytes());
    }
}

const FILE_BLOCK: usize = 64 * 1024;

fn receive_file<W: Write>(file: W) -> std::io::BufWriter<W> {
    std::io::BufWriter::with_capacity(FILE_BLOCK, file)
}

fn finish_file<W: Write>(mut file: std::io::BufWriter<W>) -> std::io::Result<()> {
    let result = file.flush();
    drop(file.into_parts());
    result
}

struct Incoming {
    file: std::io::BufWriter<std::fs::File>,
    target: Target,
    name: String,
    written: u64,
    size: Option<u64>,
}

enum Mode {
    Idle,
    Asking { waiting: Vec<u8> },
    Receiving { rx: Receiver, file: Option<Box<Incoming>>, deadline: Instant, shown: Instant },
    Offered { waiting: Vec<u8> },
    Sending { tx: Box<Sender>, names: Vec<String>, sizes: Vec<u64>, confirmed: u64, shown: Instant, deadline: Option<Instant> },
}

pub struct Transfer {
    mode: Mode,
    downloads: PathBuf,
    trailer: Vec<&'static [u8]>,
    prefix: Option<(usize, Instant)>,
}

struct LocalFile {
    file: std::fs::File,
    len: u64,
    id: usize,
    window: Arc<Mutex<ReadWindow>>,
}

#[derive(Default)]
struct ReadWindow {
    file: usize,
    bytes: Vec<u8>,
    start: u64,
    next: u64,
}

fn read_file(file: &std::fs::File, offset: u64, buf: &mut [u8]) -> usize {
    #[cfg(test)]
    tests::READS.with(|n| n.set(n.get() + 1));
    #[cfg(windows)]
    let read = std::os::windows::fs::FileExt::seek_read(file, buf, offset);
    #[cfg(unix)]
    let read = std::os::unix::fs::FileExt::read_at(file, buf, offset);
    read.unwrap_or(0)
}

impl Source for LocalFile {
    fn len(&self) -> u64 { self.len }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> usize {
        if buf.is_empty() || offset >= self.len { return 0; }
        let mut window = self.window.lock().unwrap();
        let remaining = self.len - offset;
        if remaining <= 1024 || remaining <= buf.len() as u64 {
            window.bytes.clear();
            let count = remaining.min(buf.len() as u64) as usize;
            return read_file(&self.file, offset, &mut buf[..count]);
        }
        if window.file != self.id || offset != window.next || offset < window.start || offset - window.start >= window.bytes.len() as u64 {
            window.file = self.id;
            window.start = offset;
            let block = ((remaining - 1) / 1024 * 1024).min(FILE_BLOCK as u64) as usize;
            window.bytes.resize(block, 0);
            let n = read_file(&self.file, offset, &mut window.bytes);
            window.bytes.truncate(n);
        }
        let available = &window.bytes[(offset - window.start) as usize..];
        let count = buf.len().min(available.len());
        buf[..count].copy_from_slice(&available[..count]);
        window.next = offset + count as u64;
        count
    }
}

fn human(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

fn abort_sequence() -> Vec<u8> {
    let mut b = vec![0x18; 8];
    b.extend([0x08; 8]);
    b
}

impl Transfer {
    pub fn new(downloads: PathBuf) -> Self {
        Self { mode: Mode::Idle, downloads, trailer: Vec::new(), prefix: None }
    }

    #[cfg(test)]
    pub fn waiting(&self) -> bool {
        matches!(self.mode, Mode::Offered { .. })
    }

    #[cfg(test)]
    pub fn asking(&self) -> bool {
        matches!(self.mode, Mode::Asking { .. })
    }

    pub fn active(&self) -> bool {
        !matches!(self.mode, Mode::Idle)
    }

    #[cfg(test)]
    pub fn input(&mut self, bytes: &[u8]) -> Outcome {
        let mut out = Outcome::default();
        if let Some(plain) = self.input_into(bytes, &mut out) { out.passthrough(plain); }
        out
    }

    pub fn input_into<'a>(&mut self, bytes: &'a [u8], out: &mut Outcome) -> Option<&'a [u8]> {
        match &mut self.mode {
            Mode::Idle => return self.idle(bytes, out),
            Mode::Receiving { .. } => self.receive(bytes, out),
            Mode::Asking { waiting } | Mode::Offered { waiting } => {
                waiting.extend_from_slice(bytes);
                if waiting.len() > MAX_WAITING {
                    let text = std::mem::take(waiting);
                    self.mode = Mode::Idle;
                    out.passthrough(&text);
                    out.note = Some(Note::Ended);
                }
            }
            Mode::Sending { .. } => self.send(bytes, out),
        }
        None
    }

    fn strip<'a>(&mut self, mut bytes: &'a [u8]) -> &'a [u8] {
        while let Some((&first, tail)) = bytes.split_first() {
            if self.trailer.is_empty() {
                break;
            }
            match self.trailer.iter().position(|stage| stage.contains(&first)) {
                Some(stage) => {
                    self.trailer.drain(..=stage);
                    bytes = tail;
                }
                None => self.trailer.clear(),
            }
        }
        bytes
    }

    pub fn prefix_pending(&self) -> bool { self.prefix.is_some() }

    pub fn flush_prefix(&mut self, out: &mut Outcome) {
        if let Some((len, _)) = self.prefix.take() { out.passthrough(&PREFIX[..len]); }
    }

    fn plain<'a>(&mut self, bytes: &'a [u8]) -> &'a [u8] {
        let keep = (1..=bytes.len().min(PREFIX.len())).rev().find(|&len| bytes.ends_with(&PREFIX[..len])).unwrap_or(0);
        if keep != 0 { self.prefix = Some((keep, Instant::now() + PREFIX_IDLE)); }
        &bytes[..bytes.len() - keep]
    }

    fn idle<'a>(&mut self, bytes: &'a [u8], out: &mut Outcome) -> Option<&'a [u8]> {
        let bytes = self.strip(bytes);
        if bytes.is_empty() { return None; }
        if let Some((held, _)) = self.prefix.take() {
            let count = bytes.len().min(PREFIX.len());
            let mut bridge = [0; PREFIX.len() * 2];
            bridge[..held].copy_from_slice(&PREFIX[..held]);
            bridge[held..held + count].copy_from_slice(&bytes[..count]);
            let bridge = &bridge[..held + count];
            if let Some((at, kind)) = detect(bridge) {
                out.passthrough(&bridge[..at]);
                self.offer(kind, [&bridge[at..held], bytes].concat(), out);
                return None;
            }
            if bytes.len() < PREFIX.len() {
                out.passthrough(self.plain(bridge));
                return None;
            }
            out.passthrough(&PREFIX[..held]);
        }
        match detect(bytes) {
            None => {
                let plain = self.plain(bytes);
                if out.terminal.is_empty() { return Some(plain); }
                out.passthrough(plain);
            }
            Some((at, kind)) => {
                out.passthrough(&bytes[..at]);
                self.offer(kind, bytes[at..].to_vec(), out);
            }
        }
        None
    }

    fn offer(&mut self, kind: Detected, waiting: Vec<u8>, out: &mut Outcome) {
        self.trailer.clear();
        match kind {
            Detected::Receive => {
                out.say(Message::Incoming);
                self.mode = Mode::Asking { waiting };
                out.note = Some(Note::Incoming);
            }
            Detected::Send => {
                out.say(Message::Offered);
                self.mode = Mode::Offered { waiting };
                out.note = Some(Note::AwaitingFiles);
            }
        }
    }

    fn finish(&mut self, rest: &[u8], trailer: &[&'static [u8]], out: &mut Outcome) {
        self.mode = Mode::Idle;
        self.trailer = trailer.to_vec();
        out.note = Some(Note::Ended);
        if let Some(plain) = self.idle(rest, out) { out.passthrough(plain); }
    }

    pub fn accept(&mut self) -> Outcome {
        let mut out = Outcome::default();
        let Mode::Asking { waiting } = &mut self.mode else { return out };
        let waiting = std::mem::take(waiting);
        out.say(Message::Receiving);
        self.mode = Mode::Receiving { rx: Receiver::new(), file: None, deadline: Instant::now() + RECEIVE_IDLE, shown: Instant::now() };
        out.note = Some(Note::Running);
        self.receive(&waiting, &mut out);
        out
    }

    fn receive(&mut self, bytes: &[u8], out: &mut Outcome) {
        let Mode::Receiving { rx, file, shown, deadline } = &mut self.mode else { return };
        if !bytes.is_empty() { *deadline = Instant::now() + RECEIVE_IDLE; }
        let mut ended = None;
        for event in rx.feed(bytes) {
            match event {
                RxEvent::Send(b) => out.write.push(b),
                RxEvent::FileStart { name, size } => {
                    let name = aster_ssh::sftp::local_name(&name);
                    match Target::reserve(&self.downloads, &name, Collision::KeepBoth) {
                        Ok(Destination::Collision { .. }) => unreachable!(),
                        Ok(Destination::File(target, f)) => {
                            out.say(Message::Receive(format!("{name}{}",size.map(|s| format!(" ({})",human(s))).unwrap_or_default())));
                            *file = Some(Box::new(Incoming { file: receive_file(f), target, name, written: 0, size }));
                        }
                        Err(e) => {
                            out.say(Message::Save(name,e.to_string()));
                            out.write.push(rx.abort());
                            ended = Some(&[][..]);
                            break;
                        }
                    }
                }
                RxEvent::Data(data) => {
                    if let Some(f) = file.as_mut() {
                        if f.file.write_all(&data).is_err() {
                            out.say(Message::Write(f.name.clone()));
                            out.write.push(rx.abort());
                            *file = None;
                            ended = Some(&[][..]);
                            break;
                        }
                        f.written += data.len() as u64;
                        if shown.elapsed() >= STATUS_EVERY {
                            *shown = Instant::now();
                            let part = f.size.filter(|s| *s > 0).map(|s| format!(" {}%", f.written * 100 / s)).unwrap_or_default();
                            out.status(&format!("{} {}{part}", f.name, human(f.written)));
                        }
                    }
                }
                RxEvent::FileEnd => {
                    if let Some(f) = file.take() {
                        if finish_file(f.file).is_err() {
                            out.say(Message::Write(f.name));
                            out.write.push(rx.abort());
                            ended = Some(&[][..]);
                            break;
                        }
                        match f.target.finish() {
                            Ok(path) => out.say(Message::Saved(f.name,path.display().to_string())),
                            Err(e) => { out.say(Message::Save(f.name,e.to_string())); out.write.push(rx.abort()); ended = Some(&[][..]); break; }
                        }
                    }
                }
                RxEvent::Done => {
                    out.say(Message::Complete);
                    ended = Some(&GOODBYE[..]);
                }
                RxEvent::Aborted => {
                    drop(file.take());
                    out.say(Message::Cancelled);
                    ended = Some(&CANCEL_TAIL[..]);
                }
            }
        }
        if let Some(trailer) = ended {
            let rest = rx.rest();
            self.finish(&rest, trailer, out);
        }
    }

    fn send(&mut self, bytes: &[u8], out: &mut Outcome) {
        let Mode::Sending { tx, names, sizes, shown, deadline, confirmed } = &mut self.mode else { return };
        let mut ended = None;
        for event in tx.feed(bytes) {
            if matches!(event, TxEvent::Skipped(_) | TxEvent::FileDone(_)) { *confirmed = 0; }
            match event {
                TxEvent::Progress { file, sent } => {
                    if sent <= *confirmed || sizes.get(file).is_none_or(|&limit| sent > limit) { continue; }
                    *confirmed = sent;
                    if deadline.is_some() { *deadline = Some(Instant::now() + RECEIVE_IDLE); }
                    if shown.elapsed() >= STATUS_EVERY {
                        *shown = Instant::now();
                        let total = sizes.get(file).copied().unwrap_or(0).max(1);
                        out.status(&format!("{} {}%", names.get(file).cloned().unwrap_or_default(), sent * 100 / total));
                    }
                }
                TxEvent::FileDone(i) => out.say(Message::Sent(names.get(i).cloned().unwrap_or_default())),
                TxEvent::Skipped(i) => out.say(Message::Skipped(names.get(i).cloned().unwrap_or_default())),
                TxEvent::Done => {
                    out.say(Message::Complete);
                    ended = Some(&LINE_END[..]);
                }
                TxEvent::Aborted => {
                    out.say(Message::Cancelled);
                    ended = Some(&CANCEL_TAIL[..]);
                }
            }
        }
        out.pump = ended.is_none();
        if let Some(trailer) = ended {
            if let Some(last) = tx.poll() {
                out.write.push(last);
            }
            let rest = tx.rest();
            self.finish(&rest, trailer, out);
        }
    }

    pub fn send_files(&mut self, paths: &[PathBuf]) -> Outcome {
        let mut out = Outcome::default();
        let Mode::Offered { waiting } = &mut self.mode else { return out };
        let waiting = std::mem::take(waiting);
        let mut files = Vec::new();
        let (mut names, mut sizes) = (Vec::new(), Vec::new());
        let window = Arc::<Mutex<ReadWindow>>::default();
        for (id, path) in paths.iter().enumerate() {
            match open(path, id, window.clone()) {
                Ok(file) => {
                    names.push(aster_ssh::sftp::local_name(&file.name));
                    sizes.push(file.source.len());
                    files.push(file);
                }
                Err(e) => out.say(e),
            }
        }
        if files.is_empty() {
            self.mode = Mode::Offered { waiting };
            return out;
        }
        out.say(Message::Sending(names.join(", ")));
        self.mode = Mode::Sending { tx: Box::new(Sender::new(files)), names, sizes, confirmed: 0, shown: Instant::now(), deadline: None };
        out.note = Some(Note::Running);
        self.send(&waiting, &mut out);
        out
    }

    pub fn waiting_for_receiver(&self) -> bool {
        matches!(self.mode, Mode::Sending { deadline: None, .. })
    }

    pub fn control_written(&mut self, when: Instant) {
        if let Mode::Sending { deadline, .. } = &mut self.mode {
            *deadline = Some(when + RECEIVE_IDLE);
        }
    }

    pub fn receive_deadline(&self) -> Option<Instant> {
        if let Some((_, deadline)) = self.prefix { return Some(deadline); }
        match self.mode {
            Mode::Receiving { deadline, .. } => Some(deadline),
            Mode::Sending { deadline, .. } => deadline,
            _ => None,
        }
    }

    pub fn expire(&mut self, now: Instant) -> Option<Outcome> {
        if now < self.receive_deadline()? { return None; }
        if self.prefix_pending() {
            let mut out = Outcome::default();
            self.flush_prefix(&mut out);
            return Some(out);
        }
        let mut out = self.cancel();
        let reason = aster_core::i18n::tf("The operation timed out: {error}", &[("error", "ZMODEM")]);
        out.terminal.extend_from_slice(format!("[{reason}]\r\n").as_bytes());
        Some(out)
    }

    pub fn cancel(&mut self) -> Outcome {
        let mut out = Outcome::default();
        let (abort, text) = match &mut self.mode {
            Mode::Idle => return out,
            Mode::Receiving { rx, file, .. } => {
                drop(file.take());
                (rx.abort(), Message::Cancelled)
            }
            Mode::Sending { tx, .. } => (tx.abort(), Message::Cancelled),
            Mode::Offered { .. } => (abort_sequence(), Message::Cancelled),
            Mode::Asking { .. } => (abort_sequence(), Message::Refused),
        };
        out.write.push(abort);
        out.say(text);
        out.note = Some(Note::Ended);
        self.mode = Mode::Idle;
        self.trailer.clear();
        out
    }

    pub fn poll(&mut self, out: &mut Outcome) -> Option<Vec<u8>> {
        use aster_zmodem::frame::{Decoder, Item, ZPAD, ZDLE, ZDATA};
        let Mode::Sending { tx, deadline, confirmed, .. } = &mut self.mode else { return None };
        let block = tx.poll();
        if let Some(bytes) = &block {
            *deadline = None;
            if bytes.starts_with(&[ZPAD, ZDLE]) && bytes.get(3) == Some(&ZDATA) {
                if let [Item::Header(header)] = Decoder::new().feed(bytes).as_slice() {
                    *confirmed = u64::from(header.position());
                }
            }
        }
        if tx.finished() { self.send(&[], out); }
        block
    }
}

fn open(path: &Path, id: usize, window: Arc<Mutex<ReadWindow>>) -> Result<SendFile, Message> {
    let meta = std::fs::metadata(path).map_err(|e| Message::Read(path.display().to_string(), e.to_string()))?;
    if !meta.is_file() {
        return Err(Message::NotFile(path.display().to_string()));
    }
    let file = std::fs::File::open(path).map_err(|e| Message::Read(path.display().to_string(), e.to_string()))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    Ok(SendFile { name, modified, source: Box::new(LocalFile { file, len: meta.len(), id, window }) })
}

#[cfg(test)]
#[path = "../test/zmodem.rs"]
mod tests;
