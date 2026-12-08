use crate::{Column, Flags, Line, Listener, Terminal};
use alacritty_terminal::{grid::Dimensions, term::{Term, TermMode, cell::LineLength}};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::{collections::VecDeque, io::{self, Read, Write}, sync::Arc};

const BLOCK: usize = 256 * 1024;
const MAX_MB: usize = 1024;

#[derive(Default)]
pub(crate) struct Archive {
    cap: usize,
    blocks: VecDeque<Arc<[u8]>>,
    stored: usize,
    pending: Vec<u8>,
    line: String,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    blocks: Vec<Arc<[u8]>>,
    tail: Vec<u8>,
}

impl Snapshot {
    pub fn is_empty(&self) -> bool { self.blocks.is_empty() && self.tail.is_empty() }

    pub fn reader(&self) -> impl Read + '_ {
        BlockReader { blocks: self.blocks.iter(), decoder: None }.chain(self.tail.as_slice())
    }
}

struct BlockReader<'a> {
    blocks: std::slice::Iter<'a, Arc<[u8]>>,
    decoder: Option<ZlibDecoder<&'a [u8]>>,
}

impl Read for BlockReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() { return Ok(0); }
        loop {
            if self.decoder.is_none() { self.decoder = self.blocks.next().map(|b| ZlibDecoder::new(b.as_ref())); }
            let Some(decoder) = &mut self.decoder else { return Ok(0) };
            let n = decoder.read(buf)?;
            if n > 0 { return Ok(n); }
            self.decoder = None;
        }
    }
}

impl Archive {
    pub(crate) fn enabled(&self) -> bool { self.cap != 0 }

    pub(crate) fn clear(&mut self) { *self = Self { cap: self.cap, ..Default::default() }; }

    fn trim(&mut self) {
        while self.stored + self.pending.len() > self.cap {
            let Some(block) = self.blocks.pop_front() else { self.pending.clear(); break };
            self.stored -= block.len() + std::mem::size_of::<Arc<[u8]>>();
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
                let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
                encoder.write_all(&self.pending).expect("in-memory encoder");
                let block: Arc<[u8]> = encoder.finish().expect("in-memory encoder").into();
                self.stored += block.len() + std::mem::size_of::<Arc<[u8]>>();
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
                Some(secret) => self.append(&secret.clean_text(&text)),
                None => self.append(&text),
            }
            if !wrap { self.append("\n"); }
        }
        self.line = text;
    }
}

impl Terminal {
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
