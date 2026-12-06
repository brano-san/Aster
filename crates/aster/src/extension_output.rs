use crate::session::OutputReader;
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

const LIMIT: usize = 64 * 1024;
pub type Sources = BTreeMap<u64, OutputReader>;

#[derive(Default)]
pub struct Stream {
    positions: BTreeMap<u64, (u64, u64)>,
    sent: VecDeque<(Instant, usize)>,
    last: u64,
}

impl Stream {
    pub fn subscribe(sources: &Sources) -> Self {
        let positions = sources.iter().filter_map(|(&id, r)| Some((id, (r.upgrade()?.lock().unwrap().end(), 0)))).collect();
        Self { positions, ..Self::default() }
    }

    pub fn watch(&mut self, pane: u64, position: Option<u64>) {
        if let Some(position) = position { self.positions.insert(pane, (position, 0)); } else { self.positions.remove(&pane); }
    }

    pub fn poll(&mut self, sources: &Sources, now: Instant, mut send: impl FnMut(u64, &str, u64) -> bool) {
        self.sent.retain(|(time, _)| now.duration_since(*time) < Duration::from_secs(1));
        self.positions.retain(|id, _| sources.contains_key(id));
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
            if !capacity || budget == 0 { *lost += end.saturating_sub(*cursor); *cursor = end; continue; }
            if delivered || (end == *cursor && *lost == 0) { continue; }
            let (bytes, skipped) = ring.since(*cursor, budget);
            drop(ring);
            *lost += skipped;
            let pending = match std::str::from_utf8(&bytes) {
                Err(e) if e.error_len().is_none() => bytes.len() - e.valid_up_to(),
                _ => 0,
            };
            *cursor = end - pending as u64;
            let text = String::from_utf8_lossy(&bytes[..bytes.len() - pending]);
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
