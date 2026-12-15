use crate::{Column, Flags, Line, Listener, Terminal};
use alacritty_terminal::{grid::Dimensions, term::{Term, TermMode, cell::LineLength}};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::{collections::VecDeque, io::{self, Read, Write}, sync::{Arc, Mutex}};

#[cfg(test)]
std::thread_local!(static ON_COMPRESS: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) });

const BLOCK: usize = 256 * 1024;
const MAX_STAGED: usize = 4;
const MAX_MB: usize = 1024;

#[derive(Clone,Debug)]
struct Block {
    data: Arc<Vec<u8>>,
    compressed: bool,
    previous_tail: u32,
}

impl Block {
    fn cost(&self) -> usize { self.data.capacity() + std::mem::size_of::<Self>() + std::mem::size_of::<Vec<u8>>() + 2 * std::mem::size_of::<usize>() }

    fn compress(bytes: &[u8]) -> Self {
        #[cfg(test)]
        if let Some(hook) = ON_COMPRESS.take() { hook(); }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(bytes).expect("in-memory encoder");
        let mut data = encoder.finish().expect("in-memory encoder");
        data.shrink_to_fit();
        Self { data: Arc::new(data), compressed: true, previous_tail: 0 }
    }
}

#[derive(Default)]
pub(crate) struct Archive {
    cap: usize,
    store: Arc<Mutex<Store>>,
    deferred: bool,
    line: String,
}

#[derive(Default)]
struct Store {
    cap: usize,
    blocks: VecDeque<Block>,
    staged: VecDeque<Block>,
    jobs: Vec<Arc<Vec<u8>>>,
    stored: usize,
    pending: Vec<u8>,
    spare: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    blocks: Vec<Block>,
    tail: Vec<u8>,
}

impl Snapshot {
    pub fn is_empty(&self) -> bool { self.blocks.is_empty() && self.tail.is_empty() }

    pub fn reader(&self) -> impl Read + '_ {
        BlockReader { blocks: self.blocks.iter(), decoder: None, raw: &[] }.chain(self.tail.as_slice())
    }
}

struct BlockReader<'a> {
    blocks: std::slice::Iter<'a, Block>,
    raw: &'a [u8],
    decoder: Option<ZlibDecoder<&'a [u8]>>,
}

impl Read for BlockReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() { return Ok(0); }
        loop {
            if !self.raw.is_empty() { return self.raw.read(buf); }
            if let Some(decoder) = &mut self.decoder {
                let n = decoder.read(buf)?;
                if n > 0 { return Ok(n); }
                self.decoder = None;
            }
            let Some(block) = self.blocks.next() else { return Ok(0) };
            if block.compressed { self.decoder = Some(ZlibDecoder::new(&block.data)); }
            else { self.raw = &block.data; }
        }
    }
}

impl Store {
    fn snapshot(&self) -> Snapshot {
        Snapshot { blocks: self.blocks.iter().chain(&self.staged).cloned().collect(), tail: self.pending.clone() }
    }

    fn publish(&mut self, raw: Arc<Vec<u8>>, compressed: Block) {
        let Some(slot) = self.staged.iter_mut().find(|b| Arc::ptr_eq(&b.data,&raw)) else { return };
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

    fn append(&mut self, mut text: &str, deferred: bool) {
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
            if flush {
                if deferred && self.jobs.len() == MAX_STAGED {
                    let raw = self.jobs.remove(0);
                    let block = Block::compress(&raw);
                    self.publish(raw,block);
                }
                let block = if deferred {
                    let data = Arc::new(std::mem::take(&mut self.pending));
                    self.jobs.push(data.clone());
                    Block { data, compressed: false, previous_tail }
                } else {
                    let block = Block::compress(&self.pending);
                    self.pending.clear();
                    Block { previous_tail, ..block }
                };
                self.staged.push_back(block);
            }
            self.trim();
        }
    }
}

impl Archive {
    pub(crate) fn enabled(&self) -> bool { self.cap != 0 }

    pub(crate) fn clear(&mut self) {
        *self = Self { cap: self.cap, deferred: self.deferred, ..Default::default() };
        self.store.lock().unwrap().cap = self.cap;
    }

    fn pending_blocks(&mut self) -> Vec<Arc<Vec<u8>>> {
        self.deferred = false;
        std::mem::take(&mut self.store.lock().unwrap().jobs)
    }

    pub(crate) fn batch_len(&self, bytes: &[u8], size: crate::Size) -> usize {
        if !self.enabled() { return bytes.len(); }
        let bytes = &bytes[..bytes.len().min(8192)];
        let mut rows = (BLOCK / (size.cols + 1)).max(1);
        for (i,&byte) in bytes.iter().enumerate() {
            rows = rows.saturating_sub(match byte {
                b'\n'..=12 | b'D' | b'E' => 1,
                b'S' | b'M' => size.rows,
                _ => continue,
            });
            if rows == 0 { return i+1; }
        }
        bytes.len()
    }

    #[cfg(test)]
    fn append(&mut self, text: &str) {
        let mut store = self.store.lock().unwrap();
        store.cap = self.cap;
        store.append(text,self.deferred);
    }

    pub(crate) fn evicted(&mut self, term: &Term<Listener>, count: usize, protected: Option<&crate::protected_output::ProtectedOutput>) {
        if !self.enabled() || term.mode().contains(TermMode::ALT_SCREEN) { return; }
        let mut store = self.store.lock().unwrap();
        let first = term.topmost_line().0;
        let mut text = std::mem::take(&mut self.line);
        for line in first..first + count as i32 {
            let row = &term.grid()[Line(line)];
            let wrap = row[term.last_column()].flags.contains(Flags::WRAPLINE);
            text.clear();
            for col in 0..row.line_length().0 {
                let cell = &row[Column(col)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) { continue; }
                if crate::protected_output::masked(cell, &mut text) { continue; }
                text.push(cell.c);
                if let Some(extra) = cell.zerowidth() { text.extend(extra); }
            }
            match protected {
                Some(secret) => store.append(&secret.clean_line(&text),self.deferred),
                None => store.append(&text,self.deferred),
            }
            if !wrap { store.append("\n",self.deferred); }
        }
        self.line = text;
    }
}

impl Terminal {
    pub(crate) fn with_archive_batch<T>(shared: &crate::FairMutex<Self>, feed: impl FnOnce(&mut Self) -> T) -> T {
        let (output,store,blocks) = {
            let mut t = shared.lock();
            t.archive.deferred = t.archive.enabled();
            let output = feed(&mut t);
            if !t.archive.deferred { return output; }
            let jobs = t.archive.pending_blocks();
            if jobs.is_empty() { return output; }
            (output,t.archive.store.clone(),jobs)
        };
        for raw in blocks {
            let compressed = Block::compress(&raw);
            store.lock().unwrap().publish(raw,compressed);
        }
        output
    }

    pub fn archive_limit(&mut self, mb: usize) {
        self.archive.cap = mb.min(MAX_MB) * 1024 * 1024;
        if mb == 0 { self.archive = Archive::default(); } else {
            let mut store = self.archive.store.lock().unwrap();
            store.cap = self.archive.cap;
            store.trim();
        }
    }

    pub fn archive_snapshot(&self) -> Snapshot {
        self.archive.store.lock().unwrap().snapshot()
    }
}

#[cfg(test)]
#[path = "../test/archive.rs"]
mod tests;
