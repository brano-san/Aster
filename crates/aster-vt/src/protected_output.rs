use std::borrow::Cow;
use std::collections::{hash_map::RandomState, VecDeque};
use std::hash::BuildHasher;
use std::time::{Duration, Instant};

pub(crate) const PRIVATE: crate::Flags = crate::Flags::from_bits_retain(1 << 15);
const _: () = assert!(crate::Flags::all().bits() & PRIVATE.bits() == 0);

pub(crate) fn masked(cell: &crate::Cell, text: &mut String) -> bool {
    if !cell.flags.contains(PRIVATE) { return false; }
    if !text.ends_with("<secret>") { text.push_str("<secret>"); }
    true
}

struct EchoWindow {
    parser: crate::osc::Sniffer,
    mode: ModeReset,
    last: Instant,
    newline: bool,
    prompt: bool,
    marked: bool,
}

#[derive(Default)]
enum ModeReset {
    #[default] Ground,
    Escape,
    Csi,
    Private { value: u16, alternate: bool },
}

impl ModeReset {
    fn feed(&mut self, byte: u8) -> bool {
        let mut exit = false;
        *self = match (&*self, byte) {
            (_, 27) => Self::Escape,
            (Self::Escape, b'[') => Self::Csi,
            (Self::Csi, b'?') => Self::Private { value: 0, alternate: false },
            (&Self::Private { value, alternate }, b'0'..=b'9') => Self::Private {
                value: value.saturating_mul(10).saturating_add(u16::from(byte - b'0')), alternate,
            },
            (&Self::Private { value, alternate }, b';' | b'l') => {
                let alternate = alternate || matches!(value, 47 | 1047 | 1049);
                if byte == b';' { Self::Private { value: 0, alternate } }
                else { exit = alternate; Self::Ground }
            }
            _ => Self::Ground,
        };
        exit
    }
}

impl EchoWindow {
    fn idle_limit(&self, now: Instant) -> bool { now.saturating_duration_since(self.last) >= Duration::from_secs(10) }
    fn idle(&self, now: Instant) -> bool { self.idle_limit(now) || self.newline && now.saturating_duration_since(self.last) >= Duration::from_secs(2) }
}

#[derive(Clone)]
struct Pattern {
    symbols: Vec<u64>,
    fallback: Vec<usize>,
    expires: Instant,
    matched: usize,
}

impl Pattern {
    fn new(symbols: Vec<u64>, expires: Instant) -> Self {
        let mut fallback = vec![0; symbols.len()];
        for i in 1..symbols.len() {
            let mut j = fallback[i-1];
            while j > 0 && symbols[j] != symbols[i] { j = fallback[j-1]; }
            fallback[i] = j + usize::from(symbols[j] == symbols[i]);
        }
        Self { symbols, fallback, expires, matched: 0 }
    }

    fn advance(&self, mut i: usize, symbol: u64) -> usize {
        while i > 0 && self.symbols[i] != symbol { i = self.fallback[i-1]; }
        i + usize::from(self.symbols[i] == symbol)
    }
}

pub struct ProtectedOutput {
    symbols: [u64; 256],
    patterns: Vec<Pattern>,
    title_patterns: Vec<Pattern>,
    pending: VecDeque<u8>,
    committed: Vec<u8>,
    window: Option<EchoWindow>,
    pub(crate) withheld: usize,
}

impl Default for ProtectedOutput {
    fn default() -> Self {
        let key = RandomState::new();
        Self { symbols: std::array::from_fn(|b| key.hash_one(b)), patterns: Vec::new(), title_patterns: Vec::new(), pending: VecDeque::new(), committed: Vec::new(), window: None, withheld: 0 }
    }
}

impl ProtectedOutput {
    pub fn protect(&mut self, value: &[u8]) {
        let now = Instant::now();
        self.patterns.retain(|p| p.expires > now);
        let expires = now + Duration::from_secs(60);
        for line in value.split(|&b| matches!(b, b'\r' | b'\n')).filter(|line| line.len() >= 6) {
            let symbols: Vec<_> = line.iter().map(|b| self.symbols[*b as usize]).collect();
            if let Some(p) = self.patterns.iter_mut().find(|p| p.symbols == symbols) { p.expires = expires; }
            else { self.patterns.push(Pattern::new(symbols, expires)); }
        }
    }

    pub(crate) fn awaiting_echo(&self) -> bool { self.window.as_ref().is_some_and(|w| !w.idle(Instant::now())) }

    pub fn begin_echo(&mut self, value: &[u8]) {
        self.protect(value);
        let expires = Instant::now() + Duration::from_secs(60);
        self.title_patterns.retain(|p| self.window.is_some() && p.expires > Instant::now());
        for line in value.split(|&b| matches!(b, b'\r' | b'\n')).filter(|line| !line.is_empty()) {
            let symbols = line.iter().map(|b| self.symbols[*b as usize]).collect();
            if !self.title_patterns.iter().any(|p| p.symbols == symbols) { self.title_patterns.push(Pattern::new(symbols, expires)); }
        }
        self.committed.extend(self.pending.drain(..));
        for p in &mut self.patterns { p.matched = 0; }
        self.window = Some(EchoWindow { parser: Default::default(), mode: Default::default(), last: Instant::now(), newline: false, prompt: false, marked: false });
    }

    pub fn retired(&self, now: Instant) -> bool {
        self.window.as_ref().is_some_and(|w| w.idle_limit(now)) ||
            self.patterns.iter().all(|pattern| now >= pattern.expires) && self.window.as_ref().is_none_or(|w| w.idle(now))
    }

    pub fn pending(&self) -> Vec<u8> { self.committed.iter().chain(&self.pending).copied().collect() }

    pub fn filter(&mut self, bytes: &[u8]) -> Vec<u8> { self.filter_chunk(bytes).into_owned() }

    pub fn filter_chunk<'a>(&mut self, bytes: &'a [u8]) -> Cow<'a, [u8]> { self.filter_at(bytes, Instant::now()) }

    fn filter_at<'a>(&mut self, bytes: &'a [u8], now: Instant) -> Cow<'a, [u8]> {
        self.patterns.retain(|p| p.expires > now);
        self.withheld = 0;
        if let Some(window) = self.window.take_if(|w| w.idle(now)) {
            if window.idle_limit(now) { self.patterns.clear(); }
            self.title_patterns.clear();
        }
        if self.window.is_none() && self.patterns.is_empty() && self.pending.is_empty() && self.committed.is_empty() {
            return Cow::Borrowed(bytes);
        }
        let mut clean = std::mem::take(&mut self.committed);
        for &byte in bytes {
            let symbol = self.symbols[byte as usize];
            let mut prefix = 0;
            let mut matched = 0;
            for p in &mut self.patterns {
                p.matched = p.advance(p.matched, symbol);
                prefix = prefix.max(p.matched);
                if p.matched == p.symbols.len() { matched = matched.max(p.matched); }
            }
            if matched != 0 {
                self.patterns.retain(|p| p.matched != p.symbols.len());
                for p in &mut self.patterns { p.matched = 0; }
            }
            if let Some(w) = &mut self.window {
                self.withheld += 1;
                if !w.marked { clean.extend_from_slice(b"<secret>"); w.marked = true; }
                w.last = now;
                w.newline |= byte == b'\n';
                w.parser.feed(&[byte], |_, data| {
                    w.prompt |= matches!(crate::osc::command_mark(data, false), Some(crate::osc::CommandMark::Prompt { .. }));
                });
                let alternate_exit = w.mode.feed(byte);
                if w.prompt || alternate_exit { self.patterns.clear(); }
                if alternate_exit || w.newline && w.prompt { self.window = None; }
                continue;
            }
            self.pending.push_back(byte);
            let keep = if matched > 0 { matched } else { prefix };
            clean.extend(self.pending.drain(..self.pending.len().saturating_sub(keep)));
            if matched > 0 { self.pending.clear(); clean.extend_from_slice(b"<secret>"); }
        }
        Cow::Owned(clean)
    }

    pub(crate) fn frozen_mask(&self) -> Option<Self> {
        let now = Instant::now();
        let patterns: Vec<_> = self.patterns.iter().filter(|p| p.expires > now).cloned().collect();
        if patterns.is_empty() { return None; }
        Some(Self { patterns, symbols: self.symbols, ..Default::default() })
    }

    pub(crate) fn clean_frozen(&self, text: &str) -> String {
        self.clean_with(text,self.patterns.iter())
    }

    pub(crate) fn clean_line<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.patterns.is_empty() { Cow::Borrowed(text) } else { Cow::Owned(self.clean_text(text)) }
    }

    pub(crate) fn clean_text(&self, text: &str) -> String {
        let now = Instant::now();
        self.clean_with(text, self.patterns.iter().filter(|p| p.expires > now))
    }

    pub(crate) fn clean_title(&self, text: &str) -> String {
        self.clean_with(text, self.title_patterns.iter())
    }

    fn clean_with<'a>(&self, text: &str, patterns: impl Iterator<Item=&'a Pattern>) -> String {
        let mut patterns: Vec<_> = patterns.map(|p| (p, 0)).collect();
        if patterns.is_empty() { return text.to_owned(); }
        let mut clean = Vec::new();
        let mut start = 0;
        for (i, &byte) in text.as_bytes().iter().enumerate() {
            let mut matched = 0;
            for (p, j) in &mut patterns {
                *j = p.advance(*j, self.symbols[byte as usize]);
                if *j == p.symbols.len() { matched = matched.max(*j); }
            }
            if matched > 0 {
                clean.extend_from_slice(&text.as_bytes()[start..i+1-matched]);
                clean.extend_from_slice(b"<secret>");
                start = i+1;
                for (_, j) in &mut patterns { *j = 0; }
            }
        }
        clean.extend_from_slice(&text.as_bytes()[start..]);
        String::from_utf8_lossy(&clean).into_owned()
    }
}

#[cfg(test)]
#[path = "../test/protected_output.rs"]
mod tests;
