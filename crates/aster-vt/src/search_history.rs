use crate::search::Span;
use std::collections::VecDeque;

#[derive(Default)]
pub(crate) struct History {
    base: i64,
    width: usize,
    cells: VecDeque<[u32;2]>,
    wide: VecDeque<Span>,
}

impl History {
    pub fn clear(&mut self) {
        self.cells.clear();
        self.wide.clear();
    }

    pub fn len(&self) -> usize { self.cells.len() + self.wide.len() }

    fn encode(&self, (line,col): (i64,usize)) -> Option<u32> {
        if col >= self.width { return None; }
        let row = usize::try_from(line.checked_sub(self.base)?).ok()?;
        u32::try_from(row.checked_mul(self.width)?.checked_add(col)?).ok()
    }

    fn decode(&self, offset: u32) -> (i64,usize) {
        let n = offset as usize;
        (self.base + (n / self.width) as i64,n % self.width)
    }

    pub fn push(&mut self, span: Span, width: usize) {
        if self.len() == 0 {
            self.base = span.start.0;
            self.width = width;
        }
        if self.wide.is_empty() {
            if let (Some(a),Some(b)) = (self.encode(span.start),self.encode(span.end)) {
                self.cells.push_back([a,b]);
                return;
            }
            self.wide = self.iter().collect();
            self.cells = VecDeque::new();
        }
        self.wide.push_back(span);
    }

    fn iter(&self) -> impl DoubleEndedIterator<Item=Span> + '_ {
        self.cells.iter().map(|&[a,b]| Span { start: self.decode(a), end: self.decode(b) }).chain(self.wide.iter().copied())
    }

    fn get(&self, i: usize) -> Option<Span> {
        if let Some(&[a,b]) = self.cells.get(i) {
            Some(Span { start: self.decode(a), end: self.decode(b) })
        } else { self.wide.get(i).copied() }
    }

    pub fn trim(&mut self, start: (i64,usize), end: (i64,usize)) {
        let hits = Group::History(self);
        let first = hits.partition_point(|s| s.start < start);
        let tail = hits.partition_point(|s| s.end <= end).max(first);
        if self.wide.is_empty() {
            self.cells.truncate(tail);
            self.cells.drain(..first);
        } else {
            self.wide.truncate(tail);
            self.wide.drain(..first);
        }
    }
}

#[derive(Clone,Copy)]
pub(crate) enum Group<'a> {
    History(&'a History),
    Slice(&'a [Span]),
}

impl<'a> Group<'a> {
    pub fn len(self) -> usize {
        match self { Self::History(h) => h.len(), Self::Slice(s) => s.len() }
    }

    pub fn get(self, i: usize) -> Option<Span> {
        match self { Self::History(h) => h.get(i), Self::Slice(s) => s.get(i).copied() }
    }

    pub fn iter_from(self, start: usize) -> impl DoubleEndedIterator<Item=Span> + 'a {
        (start..self.len()).map(move |i| self.get(i).unwrap())
    }

    pub fn partition_point(self, mut pred: impl FnMut(Span) -> bool) -> usize {
        let (mut lo,mut hi) = (0,self.len());
        while lo < hi {
            let mid = lo + (hi-lo)/2;
            if pred(self.get(mid).unwrap()) { lo = mid + 1; } else { hi = mid; }
        }
        lo
    }
}

#[cfg(test)]
#[path = "../test/search_history.rs"]
mod tests;
