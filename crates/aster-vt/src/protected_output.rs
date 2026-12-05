use std::collections::{hash_map::RandomState, VecDeque};
use std::hash::BuildHasher;

#[derive(Default)]
struct Prefix {
    edges: Vec<(u64, usize)>,
    fallback: usize,
    depth: usize,
    complete: bool,
    matched: usize,
}

pub struct ProtectedOutput {
    symbols: [u64; 256],
    prefixes: Vec<Prefix>,
    stream: Stream,
}

#[derive(Default)]
struct Stream {
    state: usize,
    pending: VecDeque<u8>,
}

impl Default for ProtectedOutput {
    fn default() -> Self {
        let key = RandomState::new();
        Self { symbols: std::array::from_fn(|b| key.hash_one(b)), prefixes: vec![Prefix::default()], stream: Stream::default() }
    }
}

impl ProtectedOutput {
    fn edge(&self, state: usize, symbol: u64) -> Option<usize> {
        self.prefixes[state].edges.iter().find(|(edge, _)| *edge == symbol).map(|(_, next)| *next)
    }

    fn advance(&self, mut state: usize, symbol: u64) -> usize {
        loop {
            if let Some(next) = self.edge(state, symbol) { return next; }
            if state == 0 { return 0; }
            state = self.prefixes[state].fallback;
        }
    }

    pub fn protect(&mut self, value: &[u8]) {
        let mut added = false;
        for line in value.split(|&b| matches!(b, b'\r' | b'\n')).filter(|line| !line.is_empty()) {
            let mut state = 0;
            for &byte in line {
                let symbol = self.symbols[byte as usize];
                state = if let Some(next) = self.edge(state, symbol) { next } else {
                    let next = self.prefixes.len();
                    let depth = self.prefixes[state].depth + 1;
                    self.prefixes.push(Prefix { depth, ..Default::default() });
                    self.prefixes[state].edges.push((symbol, next));
                    next
                };
            }
            added |= !self.prefixes[state].complete;
            self.prefixes[state].complete = true;
        }
        if !added { return; }
        let mut queue = VecDeque::from([0]);
        while let Some(parent) = queue.pop_front() {
            for i in 0..self.prefixes[parent].edges.len() {
                let (symbol, child) = self.prefixes[parent].edges[i];
                let fallback = if parent == 0 { 0 } else { self.advance(self.prefixes[parent].fallback, symbol) };
                self.prefixes[child].fallback = fallback;
                self.prefixes[child].matched = if self.prefixes[child].complete { self.prefixes[child].depth } else { self.prefixes[fallback].matched };
                queue.push_back(child);
            }
        }
    }

    pub fn filter(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut stream = std::mem::take(&mut self.stream);
        let clean = self.filter_stream(bytes, &mut stream);
        self.stream = stream;
        clean
    }

    pub(crate) fn clean_text(&self, text: &str) -> String {
        let mut stream = Stream::default();
        let mut clean = self.filter_stream(text.as_bytes(), &mut stream);
        if !stream.pending.is_empty() { clean.extend_from_slice(b"<secret>"); }
        String::from_utf8_lossy(&clean).into_owned()
    }

    fn filter_stream(&self, bytes: &[u8], stream: &mut Stream) -> Vec<u8> {
        let mut clean = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            stream.state = self.advance(stream.state, self.symbols[byte as usize]);
            stream.pending.push_back(byte);
            let prefix = &self.prefixes[stream.state];
            let keep = if prefix.matched > 0 { prefix.matched } else { prefix.depth };
            clean.extend(stream.pending.drain(..stream.pending.len() - keep));
            if prefix.matched > 0 {
                stream.pending.make_contiguous().fill(0);
                stream.pending.clear();
                stream.state = 0;
                clean.extend_from_slice(b"<secret>");
            }
        }
        clean
    }
}

#[cfg(test)]
#[path = "../test/protected_output.rs"]
mod tests;
