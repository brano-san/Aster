use std::borrow::Cow;
use std::collections::{hash_map::RandomState, VecDeque};
use std::hash::BuildHasher;
use std::sync::Arc;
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

struct Table {
    symbols: Vec<u64>,
    fallback: Vec<usize>,
}

#[derive(Clone)]
struct Pattern {
    table: Arc<Table>,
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
        Self { table: Arc::new(Table { symbols,fallback }), expires, matched: 0 }
    }

    fn advance(&self, mut i: usize, symbol: u64) -> usize {
        while i > 0 && self.table.symbols[i] != symbol { i = self.table.fallback[i-1]; }
        i + usize::from(self.table.symbols[i] == symbol)
    }
}

pub struct ProtectedOutput {
    symbols: [u64; 256],
    patterns: Vec<Pattern>,
    title_patterns: Vec<Pattern>,
    title_open: bool,
    pending: VecDeque<u8>,
    committed: Vec<u8>,
    window: Option<EchoWindow>,
    pub(crate) withheld: usize,
}

impl Default for ProtectedOutput {
    fn default() -> Self {
        let key = RandomState::new();
        Self { symbols: std::array::from_fn(|b| key.hash_one(b)), patterns: Vec::new(), title_patterns: Vec::new(), title_open: false, pending: VecDeque::new(), committed: Vec::new(), window: None, withheld: 0 }
    }
}

impl ProtectedOutput {
    pub fn protect(&mut self, value: &[u8]) { self.register(value,false); }

    fn register(&mut self, value: &[u8], titles: bool) {
        let now = Instant::now();
        self.expire(now);
        let expires = now + Duration::from_secs(60);
        if !self.title_open { self.title_patterns.retain(|p| self.window.is_some() && p.expires > now); }
        for line in value.split(|&b| matches!(b, b'\r' | b'\n')).filter(|line| !line.is_empty() && (titles || line.len() >= 6)) {
            let symbols: Vec<_> = line.iter().map(|b| self.symbols[*b as usize]).collect();
            let current = if let Some(p) = self.patterns.iter_mut().find(|p| p.table.symbols == symbols) {
                p.expires = expires;
                p.clone()
            } else {
                let pattern = Pattern::new(symbols,expires);
                if line.len() >= 6 { self.patterns.push(pattern.clone()); }
                pattern
            };
            if titles && !self.title_patterns.iter().any(|p| p.table.symbols == current.table.symbols) {
                self.title_patterns.push(current);
            }
        }
    }

    pub(crate) fn awaiting_echo(&self) -> bool { self.window.as_ref().is_some_and(|w| !w.idle(Instant::now())) }

    pub fn begin_echo(&mut self, value: &[u8]) {
        self.register(value,true);
        self.mask_pending();
        for p in &mut self.patterns { p.matched = 0; }
        self.window = Some(EchoWindow { parser: Default::default(), mode: Default::default(), last: Instant::now(), newline: false, prompt: false, marked: false });
    }

    pub fn retired(&self, now: Instant) -> bool {
        self.window.as_ref().is_some_and(|w| w.idle_limit(now)) ||
            self.patterns.iter().all(|pattern| now >= pattern.expires) && self.window.as_ref().is_none_or(|w| w.idle(now))
    }

    fn mask_pending(&mut self) {
        if !self.pending.is_empty() {
            self.pending.clear();
            self.committed.extend_from_slice(b"<secret>");
        }
    }

    fn expire(&mut self, now: Instant) {
        if self.patterns.iter().any(|p| p.expires <= now && p.matched > 0) {
            self.mask_pending();
        }
        self.patterns.retain(|p| p.expires > now);
    }

    pub fn pending(&self) -> Vec<u8> {
        if self.retired(Instant::now()) { self.final_tail() } else { Vec::new() }
    }

    pub fn take_retired_tail(&mut self, now: Instant) -> Vec<u8> {
        if !self.retired(now) { return Vec::new(); }
        self.window = None;
        self.patterns.clear();
        self.title_patterns.clear();
        self.title_open = false;
        self.mask_pending();
        std::mem::take(&mut self.committed)
    }

    pub fn final_tail(&self) -> Vec<u8> {
        let mut tail = self.committed.clone();
        if !self.pending.is_empty() { tail.extend_from_slice(b"<secret>"); }
        tail
    }

    pub fn filter(&mut self, bytes: &[u8]) -> Vec<u8> { self.filter_chunk(bytes).into_owned() }

    pub fn filter_chunk<'a>(&mut self, bytes: &'a [u8]) -> Cow<'a, [u8]> { self.filter_at(bytes, Instant::now()) }

    fn filter_at<'a>(&mut self, bytes: &'a [u8], now: Instant) -> Cow<'a, [u8]> {
        self.filter_inner(bytes,now,None)
    }

    pub(crate) fn pending_len(&self) -> usize { self.pending.len() }

    pub(crate) fn finish_titles(&mut self, active: bool) {
        self.title_open = active;
        if !active && self.window.is_none() { self.title_patterns.clear(); }
    }

    pub(crate) fn filter_inner<'a>(&mut self, bytes: &'a [u8], now: Instant, mut masks: Option<&mut Vec<std::ops::Range<usize>>>) -> Cow<'a, [u8]> {
        let old = self.pending.len();
        self.expire(now);
        if let Some(masks) = masks.as_mut().filter(|_| old != self.pending.len()) { masks.push(0..old); }
        self.withheld = 0;
        if let Some(window) = self.window.take_if(|w| w.idle(now)) {
            if window.idle_limit(now) { self.patterns.clear(); }
        }
        if masks.is_none() { self.finish_titles(false); }
        if self.window.is_none() && self.patterns.is_empty() && self.pending.is_empty() && self.committed.is_empty() {
            return Cow::Borrowed(bytes);
        }
        let mut clean = std::mem::take(&mut self.committed);
        for (i,&byte) in bytes.iter().enumerate() {
            let symbol = self.symbols[byte as usize];
            let mut prefix = 0;
            let mut matched = 0;
            for p in &mut self.patterns {
                p.matched = p.advance(p.matched, symbol);
                prefix = prefix.max(p.matched);
                if p.matched == p.table.symbols.len() { matched = matched.max(p.matched); }
            }
            if matched != 0 {
                self.patterns.retain(|p| p.matched != p.table.symbols.len());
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
            if let Some(masks) = masks.as_mut().filter(|_| matched>0) {
                let end = old+i+1;
                masks.push(end.saturating_sub(matched)..end);
            }
            if matched > 0 { self.pending.clear(); clean.extend_from_slice(b"<secret>"); }
        }
        Cow::Owned(clean)
    }

    pub(crate) fn blocks_snapshot(&self, now: Instant, text: impl FnOnce() -> String) -> bool {
        let mut active = self.patterns.iter().filter(|p| p.expires > now).peekable();
        if active.peek().is_none() { return false; }
        let text = text();
        active.any(|pattern| {
            let mut matched = 0;
            text.bytes().any(|b| {
                matched = pattern.advance(matched,self.symbols[b as usize]);
                matched == pattern.table.symbols.len()
            })
        })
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
                if *j == p.table.symbols.len() { matched = matched.max(*j); }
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
