use crate::{Column, Flags, Line, Listener, Terminal};
use alacritty_terminal::{grid::Dimensions, term::{Term, TermMode, cell::LineLength}};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::{collections::VecDeque, io::{self, Read, Write}, sync::Arc};

#[cfg(test)]
std::thread_local!(static INLINE_COMPRESSION: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

const BLOCK: usize = 256 * 1024;
const MAX_MB: usize = 1024;

#[derive(Clone,Debug)]
struct Block {
    data: Arc<[u8]>,
    compressed: bool,
}

impl Block {
    fn cost(&self) -> usize { self.data.len() + std::mem::size_of::<Self>() }

    fn compress(bytes: &[u8]) -> Self {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(bytes).expect("in-memory encoder");
        Self { data: encoder.finish().expect("in-memory encoder").into(), compressed: true }
    }
}

#[derive(Default)]
pub(crate) struct Archive {
    cap: usize,
    blocks: VecDeque<Block>,
    deferred: Option<usize>,
    stored: usize,
    pending: Vec<u8>,
    line: String,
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

impl Archive {
    pub(crate) fn enabled(&self) -> bool { self.cap != 0 }

    pub(crate) fn clear(&mut self) {
        *self = Self { cap: self.cap, deferred: self.deferred.map(|_| 0), ..Default::default() };
    }

    fn pending_blocks(&mut self) -> Vec<Arc<[u8]>> {
        let Some(count) = self.deferred.take().filter(|&n| n != 0) else { return Vec::new() };
        self.blocks.iter().rev().take(count).map(|block| block.data.clone()).collect()
    }

    fn publish(&mut self, raw: &Arc<[u8]>, compressed: Block) {
        let Some(slot) = self.blocks.iter_mut().rev().find(|b| !b.compressed && Arc::ptr_eq(&b.data,raw)) else { return };
        self.stored = self.stored - slot.cost() + compressed.cost();
        *slot = compressed;
        self.trim();
    }

    fn trim(&mut self) {
        while self.stored + self.pending.len() > self.cap {
            let Some(block) = self.blocks.pop_front() else { self.pending.clear(); break };
            self.stored -= block.cost();
        }
    }

    fn append(&mut self, mut text: &str) {
        while !text.is_empty() {
            let room = BLOCK - self.pending.len();
            let flush = text.len() >= room;
            let mut n = text.len().min(room);
            while !text.is_char_boundary(n) { n -= 1; }
            self.pending.extend_from_slice(&text.as_bytes()[..n]);
            text = &text[n..];
            if flush {
                let block = if let Some(count) = &mut self.deferred {
                    *count += 1;
                    Block { data: Arc::from(self.pending.as_slice()), compressed: false }
                } else {
                    #[cfg(test)]
                    INLINE_COMPRESSION.with(|count| count.set(count.get()+1));
                    Block::compress(&self.pending)
                };
                self.stored += block.cost();
                self.blocks.push_back(block);
                self.pending.clear();
            }
            self.trim();
        }
    }

    pub(crate) fn evicted(&mut self, term: &Term<Listener>, count: usize, protected: Option<&crate::protected_output::ProtectedOutput>) {
        if !self.enabled() || term.mode().contains(TermMode::ALT_SCREEN) { return; }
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
                Some(secret) => self.append(&secret.clean_line(&text)),
                None => self.append(&text),
            }
            if !wrap { self.append("\n"); }
        }
        self.line = text;
    }
}

impl Terminal {
    pub(crate) fn with_archive_batch<T>(shared: &crate::FairMutex<Self>, feed: impl FnOnce(&mut Self) -> T) -> T {
        let (output,blocks) = {
            let mut t = shared.lock();
            t.archive.deferred = t.archive.enabled().then_some(0);
            let output = feed(&mut t);
            (output,t.archive.pending_blocks())
        };
        for raw in blocks {
            let compressed = Block::compress(&raw);
            shared.lock().archive.publish(&raw,compressed);
        }
        output
    }

    pub fn archive_limit(&mut self, mb: usize) {
        self.archive.cap = mb.min(MAX_MB) * 1024 * 1024;
        if mb == 0 { self.archive = Archive::default(); } else { self.archive.trim(); }
    }

    pub fn archive_snapshot(&self) -> Snapshot {
        Snapshot { blocks: self.archive.blocks.iter().cloned().collect(), tail: self.archive.pending.clone() }
    }
}

#[cfg(test)]
#[path = "../test/archive.rs"]
mod tests;
