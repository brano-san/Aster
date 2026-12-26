use crate::session::OutputReader;
use aster_core::secret_mask::{Patterns, PemState};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

const LIMIT: usize = 64 * 1024;
const CONTEXT: usize = 64 * 1024;
const LINE_CONTEXT: usize = 4096;
pub type Sources = BTreeMap<u64, OutputReader>;

const BATCH: Duration = Duration::from_millis(50);

#[derive(Clone)]
pub struct Signal {
    pane: u64,
    updates: crossbeam_channel::Sender<u64>,
    changed: Arc<AtomicBool>,
    tail: Arc<AtomicBool>,
    pending: Arc<AtomicBool>,
    wake: crossbeam_channel::Sender<()>,
}

impl Signal {
    pub fn tail(&self, pending: bool) { self.tail.store(pending, Ordering::Release); }

    pub fn notify(&self) {
        if self.changed.swap(true, Ordering::Release) { return; }
        if self.updates.send(self.pane).is_ok() && !self.pending.swap(true, Ordering::AcqRel) { let _ = self.wake.try_send(()); }
    }
}

pub struct Schedule {
    updates: crossbeam_channel::Sender<u64>,
    changed: crossbeam_channel::Receiver<u64>,
    continuation: Option<Instant>,
    pending: Arc<AtomicBool>,
    wake: crossbeam_channel::Sender<()>,
    pub events: crossbeam_channel::Receiver<()>,
    signals: BTreeMap<u64, Signal>,
    batch: Option<Instant>,
    deadlines: BTreeMap<u64, Instant>,
    ready: BTreeSet<u64>,
    active: bool,
}

impl Schedule {
    pub fn new() -> Self {
        let (wake, events) = crossbeam_channel::bounded(1);
        let (updates, changed) = crossbeam_channel::unbounded();
        Self { updates, changed, continuation: None, pending: Arc::default(), wake, events, signals: BTreeMap::new(), batch: None, deadlines: BTreeMap::new(), ready: BTreeSet::new(), active: false }
    }

    pub fn enable(&mut self, sources: &Sources, active: bool) {
        if self.active == active { return; }
        self.active = active;
        for (&pane, source) in sources { self.watch(pane, source); }
        if !active {
            self.batch = None;
            self.continuation = None;
            self.pending = Arc::default();
            (self.updates,self.changed) = crossbeam_channel::unbounded();
        }
    }

    pub fn watch(&mut self, pane: u64, source: &OutputReader) {
        if self.signals.remove(&pane).is_none() && !self.active { return; }
        self.deadlines.remove(&pane);
        if let Some(ring) = source.upgrade() {
            let signal = self.active.then(|| {
                let signal = Signal { pane, updates: self.updates.clone(), pending: self.pending.clone(), wake: self.wake.clone(), changed: Arc::default(), tail: Arc::default() };
                self.signals.insert(pane, signal.clone());
                signal.notify();
                signal
            });
            ring.lock().unwrap().set_signal(signal);
        }
    }

    pub fn forget(&mut self, pane: u64, source: &OutputReader) {
        self.signals.remove(&pane);
        self.deadlines.remove(&pane);
        if let Some(ring) = source.upgrade().filter(|_| self.active) { ring.lock().unwrap().set_signal(None); }
    }

    pub fn privacy_changed(&self) {
        for signal in self.signals.values() { signal.notify(); }
    }

    pub fn notified(&mut self, now: Instant) {
        if self.active { self.batch.get_or_insert(now + BATCH); }
    }

    pub fn next(&self) -> Option<Instant> {
        self.batch.into_iter().chain(self.continuation).chain(self.deadlines.values().copied()).min()
    }

    pub fn prepare(&mut self, sources: &Sources, now: Instant) {
        self.ready.clear();
        self.continuation = None;
        self.deadlines.retain(|pane, due| {
            if !sources.contains_key(pane) { return false; }
            if *due > now { return true; }
            self.ready.insert(*pane);
            false
        });
        if self.batch.is_some_and(|due| due <= now) {
            self.batch = None;
            self.pending.swap(false, Ordering::AcqRel);
            for pane in self.changed.try_iter() {
                let Some(signal) = self.signals.get(&pane) else { continue };
                if !signal.changed.swap(false, Ordering::Acquire) { continue; }
                self.deadlines.remove(&pane);
                self.ready.insert(pane);
                if signal.tail.load(Ordering::Acquire) {
                    if let Some(ring) = sources.get(&pane).and_then(|source| source.upgrade()) {
                        if let Some(at) = ring.lock().unwrap().publish_at() { schedule(&mut self.deadlines, pane, at); }
                    }
                }
            }
        }
    }
}

fn schedule(due: &mut BTreeMap<u64, Instant>, pane: u64, at: Instant) {
    #[cfg(test)]
    tests::DUE.set(tests::DUE.get()+1);
    due.entry(pane).and_modify(|t| *t = (*t).min(at)).or_insert(at);
}

#[derive(Default)]
struct PendingLine {
    text: String,
    published: usize,
    last_mask_end: usize,
    due: Option<Instant>,
    release: Option<Instant>,
    pem: PemState,
    discarded: bool,
}

impl PendingLine {
    fn following(before: &[u8]) -> Self {
        let text = String::from_utf8_lossy(before);
        let mut lines: Vec<_> = text.split('\n').collect();
        let begun = lines.pop().filter(|line| line.len() <= LINE_CONTEXT).unwrap_or_default();
        Self { pem: PemState::after(&lines), text: begun.to_owned(), published: begun.len(), ..Self::default() }
    }

    fn discard(&mut self, lost: &mut u64, gap: bool) {
        *lost += (self.text.len() - self.published) as u64;
        let mut pem = self.pem;
        let partial = !self.text.is_empty();
        let prefix = self.text.trim_start();
        let possible_header = prefix.contains('\x1b') || "-----BEGIN ".starts_with(prefix) || prefix.starts_with("-----BEGIN ");
        if gap || partial && possible_header {
            pem.observe("-----BEGIN PRIVATE KEY-----");
        }
        *self = Self { pem, discarded: self.discarded || gap || partial, ..Default::default() };
    }

    fn flush(&mut self, patterns: &Patterns, output: &mut String, complete: bool, now: Instant) {
        let mut end = self.text.len();
        if !complete && self.release.is_some_and(|release| now < release) {
            end = self.text.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || "_-.=+/".contains(c)).len().max(self.published);
            if self.text[self.published..].contains('\x1b') && end < self.text.len() { end = self.published; }
        }
        let body = self.text.trim_end_matches('\r');
        let mut pem = self.pem;
        let mut pos = self.published;
        patterns.visit_stream_spans(body, &mut pem, |span| {
            if span.end <= pos { return; }
            if span.end > end { end = end.min(span.start).max(pos); return; }
            if pos < span.start { output.push_str(&self.text[pos..span.start]); }
            if span.start >= self.published || self.last_mask_end != self.published { output.push_str("[redacted]"); }
            pos = span.end;
            self.last_mask_end = pos;
        });
        output.push_str(&self.text[pos..end]);
        self.published = end;
        self.due = if end < self.text.len() { self.release } else { None };
        if complete {
            self.pem = pem;
            self.text.clear();
            self.published = 0;
            self.last_mask_end = 0;
        }
    }

    fn feed(&mut self, patterns: &Patterns, text: &str, now: Instant, lost: &mut u64) -> String {
        let mut output = String::new();
        for part in text.split_inclusive('\n') {
            let body = part.strip_suffix('\n');
            let chunk = body.unwrap_or(part);
            if self.text.len() + chunk.len() > LIMIT && !self.discarded {
                *lost += (self.text.len() - self.published) as u64;
                self.text.clear();
                self.published = 0;
                self.last_mask_end = 0;
                self.due = None;
                self.discarded = true;
            }
            if self.discarded {
                *lost += chunk.len() as u64;
            } else {
                self.text.push_str(chunk);
                self.due = Some(now + Duration::from_millis(200));
                self.release = Some(now + Duration::from_secs(2));
            }
            if body.is_some() {
                if !self.discarded { self.flush(patterns, &mut output, true, now); }
                self.discarded = false;
                output.push('\n');
            }
        }
        if self.due.is_some_and(|due| now >= due) { self.flush(patterns, &mut output, false, now); }
        output
    }
}

#[derive(Default)]
pub struct Stream {
    queued: BTreeSet<u64>,
    positions: BTreeMap<u64, (u64, u64)>,
    sent: VecDeque<(Instant, usize)>,
    last: u64,
    pending: BTreeMap<u64, PendingLine>,
}

impl Stream {
    pub fn subscribe(sources: &Sources) -> Self {
        let positions = sources.iter().filter_map(|(&id, r)| Some((id, (r.upgrade()?.lock().unwrap().end(), 0)))).collect();
        Self { positions, ..Self::default() }
    }

    pub fn watch(&mut self, pane: u64, position: Option<u64>) {
        self.queued.remove(&pane);
        self.pending.remove(&pane);
        if let Some(position) = position { self.positions.insert(pane, (position, 0)); } else { self.positions.remove(&pane); }
    }

    pub fn privacy_changed(&mut self) {
        for (pane, line) in &mut self.pending {
            if let Some((_, lost)) = self.positions.get_mut(pane) { line.discard(lost, false); }
        }
    }

    #[cfg(test)]
    fn poll(&mut self, sources: &Sources, patterns: Option<&Patterns>, now: Instant, send: impl FnMut(u64, &str, u64) -> bool) {
        let mut schedule = Schedule::new();
        schedule.ready.extend(sources.keys());
        self.dispatch(sources, &mut schedule, patterns, now, send);
    }

    pub fn dispatch(&mut self, sources: &Sources, work: &mut Schedule, patterns: Option<&Patterns>, now: Instant, mut send: impl FnMut(u64, &str, u64) -> bool) {
        self.sent.retain(|(time, _)| now.duration_since(*time) < Duration::from_secs(1));
        self.queued.extend(work.ready.iter().copied());
        if patterns.is_none() { self.pending.clear(); }
        let mut budget = LIMIT - self.sent.iter().map(|(_, n)| n).sum::<usize>();
        let capacity = self.sent.len() < 20;
        use std::ops::Bound::{Excluded, Unbounded};
        while let Some(pane) = self.queued.range((Excluded(self.last), Unbounded)).next().or_else(|| self.queued.first()).copied() {
            self.queued.remove(&pane);
            #[cfg(test)]
            tests::VISITS.set(tests::VISITS.get()+1);
            let Some(source) = sources.get(&pane).and_then(|weak| weak.upgrade()) else {
                self.watch(pane, None);
                continue;
            };
            #[cfg(test)]
            tests::LOCKS.with(|n| n.set(n.get() + 1));
            let mut ring = source.lock().unwrap();
            ring.publish_idle(now);
            if let Some(at) = ring.publish_at() { schedule(&mut work.deadlines, pane, at); }
            let (cursor, lost) = self.positions.entry(pane).or_insert((ring.end(), 0));
            let end = ring.end();
            if !capacity || budget == 0 {
                let skipped = end.saturating_sub(*cursor);
                if skipped > 0 && patterns.is_some() {
                    let line = self.pending.entry(pane).or_default();
                    line.discard(lost, true);
                }
                *lost += skipped;
                *cursor = end;
                if let Some((at, _)) = self.sent.front().filter(|_| *lost != 0 || self.pending.get(&pane).is_some_and(|p| p.due.is_some())) {
                    schedule(&mut work.deadlines, pane, *at + Duration::from_secs(1));
                }
                continue;
            }
            let due = self.pending.get(&pane).and_then(|line| line.due);
            if end == *cursor && *lost == 0 && due.is_none_or(|at| now < at) {
                if let Some(at) = due { schedule(&mut work.deadlines, pane, at); }
                continue;
            }
            let before = (patterns.is_some() && !self.pending.contains_key(&pane)).then(|| {
                let unread = (end - *cursor) as usize;
                let (mut before, _) = ring.since(cursor.saturating_sub(CONTEXT as u64), CONTEXT + unread);
                before.truncate(before.len().saturating_sub(unread));
                before
            });
            let (bytes, skipped) = ring.since(*cursor, budget);
            drop(ring);
            if let Some(before) = before { self.pending.insert(pane, PendingLine::following(&before)); }
            *lost += skipped;
            let pending = match std::str::from_utf8(&bytes) {
                Err(e) if e.error_len().is_none() => bytes.len() - e.valid_up_to(),
                _ => 0,
            };
            *cursor = end - pending as u64;
            let text = String::from_utf8_lossy(&bytes[..bytes.len() - pending]);
            let text = match patterns {
                Some(patterns) => {
                    let line = self.pending.entry(pane).or_default();
                    if skipped != 0 {
                        line.discard(lost, true);
                    }
                    let text = line.feed(patterns, &text, now, lost);
                    if let Some(at) = line.due { schedule(&mut work.deadlines, pane, at); }
                    std::borrow::Cow::Owned(text)
                }
                None => text,
            };
            let mut size = text.len().min(budget);
            while !text.is_char_boundary(size) { size -= 1; }
            *lost += (text.len() - size) as u64;
            if size == 0 && *lost == 0 { continue; }
            if send(pane, &text[..size], *lost) {
                self.sent.push_back((now, size));
                *lost = 0;
                budget -= size;
            } else {
                *lost += size as u64;
                schedule(&mut work.deadlines, pane, now + BATCH);
            }
            self.last = pane;
            if budget != 0 { break; }
        }
        if !self.queued.is_empty() {
            work.continuation = Some(now + BATCH);
        }
    }
}

#[cfg(test)]
#[path = "../test/extension_output.rs"]
mod tests;
