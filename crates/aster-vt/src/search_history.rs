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
    run: usize,
    cells: VecDeque<[u32;2]>,
    wide: VecDeque<Span>,
}

impl Block {
    pub fn len(&self) -> usize { self.run.max(self.cells.len()) + self.wide.len() }

    fn encode(&self, (line,col): (i64,usize)) -> Option<u32> {
        if col >= self.width { return None; }
        let row = usize::try_from(line.checked_sub(self.base)?).ok()?;
        u32::try_from(row.checked_mul(self.width)?.checked_add(col)?.checked_add(self.offset)?).ok()
    }

    fn decode(&self, offset: u32) -> (i64,usize) {
        let n = offset as usize - self.offset;
        (self.base + (n / self.width) as i64,n % self.width)
    }

    fn extend_run(&mut self, span: Span) -> bool {
        let [a,b] = self.cells[0];
        let Some(delta) = self.stride.checked_mul(self.run).and_then(|n| u32::try_from(n).ok()) else { return false };
        if let (Some(start),Some(end)) = (a.checked_add(delta),b.checked_add(delta)) {
            if self.encode(span.start) == Some(start) && self.encode(span.end) == Some(end) {
                self.run += 1;
                return true;
            }
        }
        false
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
                    let step = a.saturating_sub(last[0]) as usize;
                    if b-a != last[1]-last[0] || step < len || self.cells.len() > 1 && self.stride != step { self.stride = 0; }
                    else { self.stride = step; }
                } else { self.stride = len; }
                self.cells.push_back([a,b]);
                if self.cells.len() == 16 && self.stride != 0 && self.stride <= width / 2 {
                    self.run = self.cells.len();
                    self.cells.truncate(1);
                }
                return;
            }
            self.wide = self.iter().collect();
            self.cells = VecDeque::new();
        }
        self.wide.push_back(span);
    }

    pub fn align_run(&mut self, oldest: i64, edge: i64, len: usize) -> Option<(i64,usize)> {
        if self.stride != len || self.len() < 2 || !self.wide.is_empty() || (self.cells[0][1]-self.cells[0][0]) as usize != len-1 { return None; }
        let last = self.get(self.len()-1)?.end;
        let gap = usize::try_from(edge-last.0).ok()?.checked_mul(self.width)?.checked_sub(last.1+1)?;
        if gap >= len { return None; }
        if self.run != 0 {
            let start = self.cells[0][0] as usize;
            let lost = usize::try_from(oldest-self.base).ok()?.checked_mul(self.width)?.checked_add(self.offset)?.saturating_sub(start).div_ceil(len);
            if lost >= self.run { return None; }
            self.run -= lost;
            self.base = oldest;
            self.offset = 0;
            self.cells[0] = [0,(len-1) as u32];
            let next = self.run * len;
            return Some((oldest+(next/self.width) as i64,next%self.width));
        }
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
        if self.run != 0 {
            if i >= self.run { return None; }
            let delta = (i*self.stride) as u32;
            let [a,b] = self.cells[0];
            return Some(Span { start:self.decode(a+delta),end:self.decode(b+delta) });
        }
        if let Some(&[a,b]) = self.cells.get(i) {
            Some(Span { start: self.decode(a), end: self.decode(b) })
        } else { self.wide.get(i).copied() }
    }

    fn discard(&mut self, n: usize) {
        if self.run != 0 {
            let delta = (n*self.stride) as u32;
            self.cells[0][0] += delta;
            self.cells[0][1] += delta;
            self.run -= n;
        } else if self.wide.is_empty() { self.cells.drain(..n); } else { self.wide.drain(..n); }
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
        let block = self.blocks.back_mut().unwrap();
        if block.run == 0 { block.push(span,width); }
        else if !block.extend_run(span) {
            let mut next = Block { first:block.first+block.len() as i64,..Default::default() };
            next.push(span,width);
            self.blocks.push_back(next);
        }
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
                block.run = block.run.min(left);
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
