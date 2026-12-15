use crate::search::Span;
use std::collections::VecDeque;

#[cfg(test)]
std::thread_local!(pub(crate) static PUSHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

#[derive(Default)]
struct Block {
    first: i64,
    base: i64,
    width: usize,
    offset: usize,
    stride: usize,
    cells: VecDeque<[u32;2]>,
    wide: VecDeque<Span>,
}

impl Block {
    pub fn len(&self) -> usize { self.cells.len() + self.wide.len() }

    fn encode(&self, (line,col): (i64,usize)) -> Option<u32> {
        if col >= self.width { return None; }
        let row = usize::try_from(line.checked_sub(self.base)?).ok()?;
        u32::try_from(row.checked_mul(self.width)?.checked_add(col)?.checked_add(self.offset)?).ok()
    }

    fn decode(&self, offset: u32) -> (i64,usize) {
        let n = offset as usize - self.offset;
        (self.base + (n / self.width) as i64,n % self.width)
    }

    pub fn push(&mut self, span: Span, width: usize) {
        #[cfg(test)]
        PUSHES.set(PUSHES.get()+1);
        if self.len() == 0 {
            self.base = span.start.0;
            self.width = width;
            self.offset = 0;
        }
        if self.wide.is_empty() {
            if self.encode(span.end).is_none() {
                if let Some(&[first,_]) = self.cells.front() {
                    let base = self.decode(first).0;
                    let shift = self.encode((base,0)).unwrap();
                    if shift != 0 {
                        for [a,b] in &mut self.cells {
                            *a -= shift;
                            *b -= shift;
                        }
                        self.base = base;
                        self.offset = 0;
                    }
                }
            }
            if let (Some(a),Some(b)) = (self.encode(span.start),self.encode(span.end)) {
                let len = (b-a) as usize + 1;
                if let Some(last) = self.cells.back() {
                    if last[1].checked_add(1) != Some(a) || len != self.stride { self.stride = 0; }
                } else { self.stride = len; }
                self.cells.push_back([a,b]);
                return;
            }
            self.wide = self.iter().collect();
            self.cells = VecDeque::new();
        }
        self.wide.push_back(span);
    }

    pub fn align_run(&mut self, oldest: i64, edge: i64, len: usize) -> Option<(i64,usize)> {
        if self.stride != len || self.cells.len() < 2 { return None; }
        let last = self.get(self.len()-1)?.end;
        let gap = usize::try_from(edge-last.0).ok()?.checked_mul(self.width)?.checked_sub(last.1+1)?;
        if gap >= len { return None; }
        let first = self.cells.partition_point(|&[a,_]| self.decode(a).0 < oldest);
        let &[start,_] = self.cells.get(first)?;
        self.cells.drain(..first);
        self.base = oldest - (start as usize / self.width) as i64;
        self.offset = start as usize % self.width;
        let next = self.cells.len() * len;
        Some((oldest+(next/self.width) as i64,next%self.width))
    }

    fn iter(&self) -> impl DoubleEndedIterator<Item=Span> + '_ {
        self.cells.iter().map(|&[a,b]| Span { start: self.decode(a), end: self.decode(b) }).chain(self.wide.iter().copied())
    }

    fn get(&self, i: usize) -> Option<Span> {
        if let Some(&[a,b]) = self.cells.get(i) {
            Some(Span { start: self.decode(a), end: self.decode(b) })
        } else { self.wide.get(i).copied() }
    }

    fn discard(&mut self, n: usize) {
        if self.wide.is_empty() { self.cells.drain(..n); } else { self.wide.drain(..n); }
        self.first += n as i64;
    }
}

#[derive(Default)]
pub(crate) struct History {
    blocks: VecDeque<Block>,
    len: usize,
}

impl History {
    pub fn clear(&mut self) { *self = Self::default(); }

    pub fn len(&self) -> usize { self.len }

    pub fn push(&mut self, span: Span, width: usize) {
        if self.blocks.is_empty() { self.blocks.push_back(Block::default()); }
        self.blocks.back_mut().unwrap().push(span,width);
        self.len += 1;
    }

    pub fn append(&mut self, other: Self) {
        if self.len == 0 { *self = other; return; }
        for mut block in other.blocks {
            block.first = self.blocks[0].first + self.len as i64;
            self.len += block.len();
            self.blocks.push_back(block);
        }
    }

    pub fn prepend(&mut self, prefix: Self) {
        for mut block in prefix.blocks.into_iter().rev() {
            block.first = self.blocks.front().map_or(0,|b| b.first) - block.len() as i64;
            self.len += block.len();
            self.blocks.push_front(block);
        }
    }

    fn get(&self, i: usize) -> Option<Span> {
        if i >= self.len { return None; }
        if self.blocks.len() == 1 { return self.blocks[0].get(i); }
        let pos = self.blocks[0].first + i as i64;
        let block = &self.blocks[self.blocks.partition_point(|b| b.first <= pos)-1];
        block.get((pos-block.first) as usize)
    }

    pub fn align_run(&mut self, oldest: i64, edge: i64, len: usize) -> Option<(i64,usize)> {
        if self.blocks.len() != 1 { return None; }
        let block = &mut self.blocks[0];
        let start = block.align_run(oldest,edge,len)?;
        self.len = block.len();
        Some(start)
    }

    pub fn trim(&mut self, start: (i64,usize), end: (i64,usize)) {
        let hits = Group::History(self);
        let mut skip = hits.partition_point(|s| s.start < start);
        let tail = hits.partition_point(|s| s.end <= end).max(skip);
        while self.len > tail {
            let block = self.blocks.back_mut().unwrap();
            let remove = self.len-tail;
            if remove < block.len() {
                let left = block.len()-remove;
                block.cells.truncate(left);
                block.wide.truncate(left);
                self.len = tail;
            } else {
                self.len -= self.blocks.pop_back().unwrap().len();
            }
        }
        self.len -= skip;
        while skip != 0 {
            let block = self.blocks.front_mut().unwrap();
            if skip < block.len() { block.discard(skip); break; }
            skip -= self.blocks.pop_front().unwrap().len();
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
