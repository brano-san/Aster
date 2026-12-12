use crate::session::OutputReader;
use aster_core::secret_mask::{Patterns, PemState};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

const LIMIT: usize = 64 * 1024;
pub type Sources = BTreeMap<u64, OutputReader>;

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
    fn flush(&mut self, patterns: &Patterns, output: &mut String, complete: bool, now: Instant) {
        let mut end = self.text.len();
        if !complete && self.release.is_some_and(|release| now < release) {
            end = self.text.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || "_-.=+/".contains(c)).len().max(self.published);
            if self.text[self.published..].contains('\x1b') && end < self.text.len() { end = self.published; }
        }
        let body = self.text.trim_end_matches('\r');
        let mut pem = self.pem;
        let mut pos = self.published;
        for span in patterns.stream_spans(body, &mut pem) {
            if span.end <= pos { continue; }
            if span.end > end { end = end.min(span.start).max(pos); break; }
            if pos < span.start { output.push_str(&self.text[pos..span.start]); }
            if span.start >= self.published || self.last_mask_end != self.published { output.push_str("[redacted]"); }
            pos = span.end;
            self.last_mask_end = pos;
        }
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
        self.pending.remove(&pane);
        if let Some(position) = position { self.positions.insert(pane, (position, 0)); } else { self.positions.remove(&pane); }
    }

    pub fn privacy_changed(&mut self) {
        for (pane, line) in std::mem::take(&mut self.pending) {
            if let Some((_, lost)) = self.positions.get_mut(&pane) { *lost += (line.text.len() - line.published) as u64; }
        }
    }

    pub fn poll(&mut self, sources: &Sources, patterns: Option<&Patterns>, now: Instant, mut send: impl FnMut(u64, &str, u64) -> bool) {
        self.sent.retain(|(time, _)| now.duration_since(*time) < Duration::from_secs(1));
        self.positions.retain(|id, _| sources.contains_key(id));
        self.pending.retain(|id, _| sources.contains_key(id));
        let mut budget = LIMIT - self.sent.iter().map(|(_, n)| n).sum::<usize>();
        let capacity = self.sent.len() < 20;
        let mut delivered = false;
        let pivot = self.last;
        use std::ops::Bound::{Excluded, Unbounded};
        for (&pane, weak) in sources.range((Excluded(pivot), Unbounded)).chain(sources.range(..=pivot)) {
            let Some(source) = weak.upgrade() else { continue };
            let mut ring = source.lock().unwrap();
            ring.publish_idle(now);
            let (cursor, lost) = self.positions.entry(pane).or_insert((ring.end(), 0));
            let end = ring.end();
            if !capacity || budget == 0 {
                let skipped = end.saturating_sub(*cursor);
                if skipped > 0 && patterns.is_some() {
                    let line = self.pending.entry(pane).or_default();
                    *lost += (line.text.len() - line.published) as u64;
                    *line = PendingLine { discarded: true, pem: line.pem, ..Default::default() };
                }
                *lost += skipped;
                *cursor = end;
                continue;
            }
            let due = self.pending.get(&pane).and_then(|line| line.due).is_some_and(|due| now >= due);
            if delivered || (end == *cursor && *lost == 0 && !due) { continue; }
            let (bytes, skipped) = ring.since(*cursor, budget);
            drop(ring);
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
                        *lost += (line.text.len() - line.published) as u64;
                        *line = PendingLine { discarded: true, pem: line.pem, ..Default::default() };
                    }
                    std::borrow::Cow::Owned(line.feed(patterns, &text, now, lost))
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
            } else { *lost += size as u64; }
            delivered = true;
            self.last = pane;
        }
    }
}

#[cfg(test)]
#[path = "../test/extension_output.rs"]
mod tests;
