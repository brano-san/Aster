use crate::{protected_output::ProtectedOutput, Cell, Column, Flags, Line, Listener, Terminal};
use alacritty_terminal::{grid::{Dimensions, Row}, term::{Term, TermMode, cell::LineLength}};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::{collections::VecDeque, io::{self, Read, Write}, sync::{Arc, Mutex}};

#[cfg(test)]
std::thread_local!(static ON_COMPRESS: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) });

#[cfg(test)]
std::thread_local! {
    static EMPTY_LOCKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LINE_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static SEALED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FAIL_SPAWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BEFORE_DRAIN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    static COMPRESSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

const BLOCK: usize = 256 * 1024;
const MAX_STAGED: usize = 4;
const MAX_MB: usize = 1024;

struct Page {
    rows: Vec<Row<Cell>>,
    mask: Option<Arc<ProtectedOutput>>,
}

impl std::fmt::Debug for Page {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Page").field("rows",&self.rows.len()).finish()
    }
}

fn row_text(row: &Row<Cell>, text: &mut String) -> bool {
    text.clear();
    for col in 0..row.line_length().0 {
        let cell = &row[Column(col)];
        if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            crate::command_marks::append_cell(text,cell);
        }
    }
    !row[..].last().unwrap().flags.contains(Flags::WRAPLINE)
}

impl Page {
    fn bytes(&self) -> usize {
        self.rows.len() * (std::mem::size_of::<Row<Cell>>() + std::mem::size_of_val(&self.rows[0][..]))
    }

    fn text(&self) -> String {
        let mut out = String::new();
        let mut line = String::new();
        for row in &self.rows {
            let newline = row_text(row,&mut line);
            if let Some(mask) = &self.mask { out.push_str(&mask.clean_frozen(&line)); }
            else { out.push_str(&line); }
            if newline { out.push('\n'); }
        }
        out
    }
}

#[derive(Clone,Debug)]
enum PageState {
    Rows(Arc<Page>),
    Packed(Arc<[Block]>),
}

#[derive(Clone,Debug)]
struct Block {
    data: Arc<Vec<u8>>,
    page: Option<Arc<Mutex<PageState>>>,
    compressed: bool,
    previous_tail: u32,
    lines: usize,
    ends_line: bool,
}

fn line_count(bytes: &[u8]) -> usize {
    #[cfg(test)]
    LINE_SCANS.set(LINE_SCANS.get()+1);
    bytes.iter().filter(|&&b| b == b'\n').count()
}

impl Block {
    fn cost(&self) -> usize { self.data.capacity() + std::mem::size_of::<Self>() + std::mem::size_of::<Vec<u8>>() + 2 * std::mem::size_of::<usize>() }

    fn compress(bytes: &[u8]) -> Self {
        Self::compress_counted(bytes,line_count(bytes),bytes.ends_with(b"\n"))
    }

    fn compress_counted(bytes: &[u8], lines: usize, ends_line: bool) -> Self {
        #[cfg(test)]
        COMPRESSIONS.set(COMPRESSIONS.get()+1);
        #[cfg(test)]
        if let Some(hook) = ON_COMPRESS.take() { hook(); }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(bytes).expect("in-memory encoder");
        let mut data = encoder.finish().expect("in-memory encoder");
        data.shrink_to_fit();
        Self { data: Arc::new(data), page: None, compressed: true, previous_tail: 0, lines, ends_line }
    }
}

struct Generation(u64);

impl Default for Generation {
    fn default() -> Self {
        use std::sync::atomic::{AtomicU64,Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1,Ordering::Relaxed))
    }
}

#[derive(Default)]
pub(crate) struct Archive {
    generation: Generation,
    live: Arc<()>,
    cap: usize,
    store: Arc<Mutex<Store>>,
    deferred: bool,
    line: String,
}

#[derive(Default)]
struct Store {
    owner: Option<std::sync::Weak<()>>,
    cap: usize,
    blocks: VecDeque<Block>,
    staged: VecDeque<Block>,
    running: bool,
    queued: usize,
    space: Arc<std::sync::Condvar>,
    stored: usize,
    pending: Vec<u8>,
    spare: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    generation: u64,
    blocks: Vec<Block>,
    tail: Vec<u8>,
}

impl Snapshot {
    pub fn generation(&self) -> u64 { self.generation }

    pub fn is_empty(&self) -> bool { self.blocks.is_empty() && self.tail.is_empty() }

    pub fn reader(&self) -> impl Read + '_ { self.reader_from_line(0) }

    pub fn reader_from_line(&self, line: usize) -> impl Read + '_ {
        self.reader_from_line_cancellable(line,|| false)
    }

    pub fn reader_from_line_cancellable<'a>(&'a self, line: usize, cancelled: impl Fn() -> bool + 'a) -> impl Read + 'a {
        let start = self.blocks.partition_point(|b| b.lines < line || b.lines == line && b.ends_line);
        let skipped = start.checked_sub(1).map_or(0,|i| self.blocks[i].lines);
        BlockReader { blocks: self.blocks[start..].iter(), parts: None, decoder: None, raw: &[], page: io::Cursor::default(), tail: &self.tail, skip: line - skipped, cancelled }
    }
}

struct Compressed(Arc<Vec<u8>>);

impl AsRef<[u8]> for Compressed {
    fn as_ref(&self) -> &[u8] { &self.0 }
}

struct BlockReader<'a,F> {
    blocks: std::slice::Iter<'a, Block>,
    raw: &'a [u8],
    page: io::Cursor<Vec<u8>>,
    parts: Option<(Arc<[Block]>,usize)>,
    decoder: Option<ZlibDecoder<io::Cursor<Compressed>>>,
    tail: &'a [u8],
    skip: usize,
    cancelled: F,
}

#[cfg(test)]
std::thread_local!(static DECODERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

#[cfg(test)]
std::thread_local!(static DECODED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

impl<F: Fn() -> bool> BlockReader<'_,F> {
    fn next_bytes(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut previous = None;
        loop {
            if (self.cancelled)() { return Err(io::Error::other("archive read cancelled")); }
            if !self.raw.is_empty() { return self.raw.read(buf); }
            let n = self.page.read(buf)?;
            if n > 0 { return Ok(n); }
            if let Some(decoder) = &mut self.decoder {
                let n = decoder.read(buf)?;
                if n > 0 { return Ok(n); }
                previous = self.decoder.take();
            }
            let data = if let Some((parts,index)) = &mut self.parts {
                let Some(part) = parts.get(*index) else {
                    self.parts = None;
                    continue;
                };
                *index += 1;
                part.data.clone()
            } else {
                let Some(block) = self.blocks.next() else { return self.tail.read(buf) };
                if let Some(slot) = &block.page {
                    let state = slot.lock().unwrap().clone();
                    match state {
                        PageState::Rows(page) => self.page = io::Cursor::new(page.text().into_bytes()),
                        PageState::Packed(parts) => self.parts = Some((parts,0)),
                    }
                    continue;
                }
                if !block.compressed {
                    self.raw = &block.data;
                    continue;
                }
                block.data.clone()
            };
            let input = io::Cursor::new(Compressed(data));
            #[cfg(test)]
            DECODED.set(DECODED.get()+1);
            self.decoder = Some(if let Some(mut decoder) = previous.take() {
                decoder.reset(input);
                decoder
            } else {
                #[cfg(test)]
                DECODERS.set(DECODERS.get()+1);
                ZlibDecoder::new(input)
            });
        }
    }
}

impl<F: Fn() -> bool> Read for BlockReader<'_,F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() { return Ok(0); }
        loop {
            let n = self.next_bytes(buf)?;
            if self.skip == 0 || n == 0 { return Ok(n); }
            for i in 0..n {
                if buf[i] != b'\n' { continue; }
                self.skip -= 1;
                if self.skip == 0 {
                    buf.copy_within(i+1..n,0);
                    if i+1 < n { return Ok(n-i-1); }
                    break;
                }
            }
        }
    }
}

impl Store {
    fn snapshot(&self) -> Snapshot {
        let mut lines = 0;
        let blocks = self.blocks.iter().chain(&self.staged).cloned().map(|mut block| {
            lines += block.lines;
            block.lines = lines;
            block
        }).collect();
        Snapshot { generation: 0, blocks, tail: self.pending.clone() }
    }

    fn publish(&mut self, raw: Arc<Vec<u8>>, compressed: Block) {
        let Some(slot) = self.staged.iter_mut().find(|b| Arc::ptr_eq(&b.data,&raw)) else { return };
        self.queued -= raw.len();
        self.space.notify_all();
        *slot = Block { previous_tail: slot.previous_tail, ..compressed };
        if let Ok(mut data) = Arc::try_unwrap(raw) {
            data.clear();
            self.spare = data;
        }
        self.trim();
    }

    fn trim(&mut self) {
        loop {
            let tail = self.staged.front().map_or(self.pending.len(),|block| block.previous_tail as usize);
            while self.stored + tail > self.cap {
                let Some(block) = self.blocks.pop_front() else { break };
                self.stored -= block.cost();
            }
            if !self.staged.front().is_some_and(|b| b.compressed) { break; }
            let block = self.staged.pop_front().unwrap();
            self.stored += block.cost();
            self.blocks.push_back(block);
        }
    }

    fn drain(store: &Arc<Mutex<Store>>) {
        loop {
            let job = {
                let mut store = store.lock().unwrap();
                if store.owner.as_ref().is_some_and(|owner| owner.strong_count()==0) {
                    store.blocks.clear();
                    store.stored = 0;
                    while store.staged.front().is_some_and(|b| b.page.as_ref().is_none_or(|slot| Arc::strong_count(slot)==1)) {
                        store.staged.pop_front();
                    }
                }
                let Some(job) = store.staged.front().cloned() else {
                    store.running = false;
                    store.queued = 0;
                    store.space.notify_all();
                    return;
                };
                job
            };
            if let Some(slot) = job.page {
                let PageState::Rows(page) = slot.lock().unwrap().clone() else { unreachable!() };
                let bytes = page.bytes();
                let text = page.text();
                let mut blocks = Vec::new();
                let mut rest = text.as_str();
                while !rest.is_empty() {
                    let mut n = BLOCK.min(rest.len());
                    while !rest.is_char_boundary(n) { n -= 1; }
                    blocks.push(Block::compress(&rest.as_bytes()[..n]));
                    rest = &rest[n..];
                }
                *slot.lock().unwrap() = PageState::Packed(Arc::from(blocks.as_slice()));
                drop(page);
                let mut store = store.lock().unwrap();
                store.staged.pop_front();
                store.queued -= bytes;
                store.space.notify_all();
                for block in blocks.into_iter().rev() { store.staged.push_front(block); }
                store.trim();
            } else {
                let block = Block::compress_counted(&job.data,job.lines,job.ends_line);
                store.lock().unwrap().publish(job.data,block);
            }
        }
    }

    fn start(&mut self, live: &Arc<()>) -> bool {
        if self.owner.is_none() { self.owner = Some(Arc::downgrade(live)); }
        if self.running || self.staged.is_empty() { return false; }
        self.running = true;
        true
    }

    fn seal(&mut self, previous_tail: u32) {
        let data = Arc::new(std::mem::take(&mut self.pending));
        self.queued += data.len();
        #[cfg(test)]
        SEALED.set(SEALED.get()+1);
        self.staged.push_back(Block { lines: line_count(&data), ends_line: data.ends_with(b"\n"), data, page: None, compressed: false, previous_tail });
    }

    fn append(&mut self, mut text: &str) {
        while !text.is_empty() {
            if self.pending.capacity() == 0 {
                self.pending = std::mem::take(&mut self.spare);
                self.pending.reserve_exact(BLOCK);
            }
            let previous_tail = self.pending.len() as u32;
            let room = BLOCK - self.pending.len();
            let flush = text.len() >= room;
            let mut n = text.len().min(room);
            while !text.is_char_boundary(n) { n -= 1; }
            self.pending.extend_from_slice(&text.as_bytes()[..n]);
            text = &text[n..];
            if flush { self.seal(previous_tail); }
            self.trim();
        }
    }
}

fn schedule(store: Arc<Mutex<Store>>) -> bool {
    #[cfg(test)]
    let retry = FAIL_SPAWN.replace(false);
    #[cfg(not(test))]
    let retry = false;
    if !retry {
        let work = store.clone();
        if std::thread::Builder::new().spawn(move || Store::drain(&work)).is_ok() { return true; }
    }
    fallback().is_some_and(|sender| sender.send(store).is_ok())
}

fn fallback() -> Option<&'static std::sync::mpsc::Sender<Arc<Mutex<Store>>>> {
    type Jobs = std::sync::mpsc::Sender<Arc<Mutex<Store>>>;
    static SENDER: std::sync::OnceLock<Jobs> = std::sync::OnceLock::new();
    if let Some(sender) = SENDER.get() { return Some(sender); }
    let (send,recv) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("archive-retry".into()).spawn(move || {
        for store in recv { Store::drain(&store); }
    }).ok()?;
    Some(SENDER.get_or_init(|| send))
}

impl Archive {
    pub(crate) fn enabled(&self) -> bool { self.cap != 0 }

    pub(crate) fn clear(&mut self) {
        *self = Self { cap: self.cap, deferred: self.deferred, ..Default::default() };
        self.store.lock().unwrap().cap = self.cap;
    }

    #[cfg(test)]
    fn pending_blocks(&mut self) -> Vec<Arc<Vec<u8>>> {
        self.deferred = false;
        self.store.lock().unwrap().staged.iter().take(MAX_STAGED).map(|b| b.data.clone()).collect()
    }

    pub(crate) fn batch_len(&self, bytes: &[u8], size: crate::Size) -> usize {
        if !self.enabled() { return bytes.len(); }
        let bytes = &bytes[..bytes.len().min(8192)];
        let mut rows = (BLOCK / (size.cols + 1)).max(1);
        let mut possible_control = true;
        for (i,&byte) in bytes.iter().enumerate() {
            let cost = match byte {
                b'\n'..=12 => 1,
                b'D' | b'E' if possible_control => 1,
                b'S' | b'M' if possible_control => size.rows,
                _ => 0,
            };
            possible_control = match byte {
                27 | 0x9b => true,
                b'[' => possible_control,
                0x40..=0x7e => false,
                _ => possible_control,
            };
            rows = rows.saturating_sub(cost);
            if rows == 0 { return i+1; }
        }
        bytes.len()
    }

    #[cfg(test)]
    fn append(&mut self, text: &str) {
        let mut store = self.store.lock().unwrap();
        store.cap = self.cap;
        store.append(text);
        if !self.deferred && store.start(&self.live) {
            drop(store);
            Store::drain(&self.store);
        }
    }

    pub(crate) fn shrink(&mut self, term: &mut Term<Listener>, keep: usize, protected: Option<&ProtectedOutput>) {
        let count = term.history_size().saturating_sub(keep);
        if count == 0 || !self.enabled() || term.mode().contains(TermMode::ALT_SCREEN) { return; }
        let mask = protected.and_then(ProtectedOutput::frozen_mask).map(Arc::new);
        let chunk = (BLOCK / (4 * term.columns() + 1)).max(1);
        let first = term.topmost_line().0;
        let mut pages = Vec::new();
        for start in (0..count).step_by(chunk) {
            let mut lines = 0;
            let mut ends_line = false;
            let rows = (start..(start+chunk).min(count)).map(|i| {
                let row = std::mem::take(&mut term.grid_mut()[Line(first+i as i32)]);
                ends_line = !row[..].last().unwrap().flags.contains(Flags::WRAPLINE);
                lines += usize::from(ends_line);
                row
            }).collect();
            pages.push((Arc::new(Page { rows, mask: mask.clone() }),lines,ends_line));
        }
        term.grid_mut().update_history(keep);
        term.grid_mut().truncate();
        let mut store = self.store.lock().unwrap();
        if !store.pending.is_empty() {
            let previous = store.pending.len() as u32;
            store.seal(previous);
        }
        for (page,lines,ends_line) in pages {
            store.queued += page.bytes();
            store.staged.push_back(Block { data: Arc::default(), page: Some(Arc::new(Mutex::new(PageState::Rows(page)))), compressed: false, previous_tail: 0, lines, ends_line });
        }
        if store.start(&self.live) {
            let owner = self.store.clone();
            drop(store);
            if !schedule(owner) {
                let mut store = self.store.lock().unwrap();
                store.running = false;
                store.space.notify_all();
            }
        }
    }

    pub(crate) fn evicted(&mut self, term: &Term<Listener>, count: usize, protected: Option<&crate::protected_output::ProtectedOutput>) {
        if !self.enabled() || count == 0 && self.deferred || term.mode().contains(TermMode::ALT_SCREEN) { return; }
        #[cfg(test)]
        if count == 0 && self.deferred { EMPTY_LOCKS.set(EMPTY_LOCKS.get()+1); }
        let mut store = self.store.lock().unwrap();
        let first = term.topmost_line().0;
        let mut text = std::mem::take(&mut self.line);
        for line in first..first + count as i32 {
            let row = &term.grid()[Line(line)];
            let newline = row_text(row,&mut text);
            match protected {
                Some(secret) => store.append(&secret.clean_line(&text)),
                None => store.append(&text),
            }
            if newline { store.append("\n"); }
        }
        if !self.deferred && store.start(&self.live) {
            drop(store);
            Store::drain(&self.store);
        }
        self.line = text;
    }
}

impl Terminal {
    pub(crate) fn with_archive_batch<T>(shared: &crate::FairMutex<Self>, feed: impl FnOnce(&mut Self) -> T) -> T {
        let mut t = shared.lock();
        t.archive.deferred = t.archive.enabled();
        let output = feed(&mut t);
        if !std::mem::take(&mut t.archive.deferred) { return output; }
        let mut store = t.archive.store.lock().unwrap();
        if store.start(&t.archive.live) {
            let owner = t.archive.store.clone();
            drop(store);
            drop(t);
            #[cfg(test)]
            if let Some(hook) = BEFORE_DRAIN.take() { hook(); }
            Store::drain(&owner);
        } else if store.queued >= MAX_STAGED * BLOCK {
            let space = store.space.clone();
            let pending = t.archive.store.clone();
            drop(store);
            drop(t);
            drop(space.wait_while(pending.lock().unwrap(),|s| s.running && s.queued >= MAX_STAGED * BLOCK).unwrap());
        }
        output
    }

    pub fn archive_limit(&mut self, mb: usize) {
        if mb > 0 { fallback(); }
        self.archive.cap = mb.min(MAX_MB) * 1024 * 1024;
        if mb == 0 { self.archive = Archive::default(); } else {
            let mut store = self.archive.store.lock().unwrap();
            store.cap = self.archive.cap;
            store.trim();
        }
    }

    pub fn archive_generation(&self) -> u64 { self.archive.generation.0 }

    pub fn archive_snapshot(&self) -> Snapshot {
        Snapshot { generation: self.archive_generation(), ..self.archive.store.lock().unwrap().snapshot() }
    }
}

#[cfg(test)]
#[path = "../test/archive.rs"]
mod tests;
