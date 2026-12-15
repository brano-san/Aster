use std::ops::Range;

const BYTES: usize = 4096;
const WORDS: usize = BYTES / u64::BITS as usize;

#[derive(Clone, Debug)]
enum Breaks {
    Sparse(Box<[u16]>),
    Dense(Box<[u64; WORDS]>),
}

impl Breaks {
    fn new(text: &str, start: usize, end: usize) -> (Self, usize) {
        let mut first = start;
        let mut last = end;
        while first < last && !text.is_char_boundary(first) { first += 1; }
        while first < last && !text.is_char_boundary(last) { last -= 1; }
        if first == last { return (Self::Sparse(Box::default()), 0); }
        let mut offsets = [0; size_of::<[u64; WORDS]>() / size_of::<u16>()];
        let mut count = 0;
        for (i, _) in text[first..last].match_indices('\n') {
            if count == offsets.len() {
                let mut words = Box::new([0; WORDS]);
                for &offset in &offsets {
                    let at = offset as usize;
                    words[at / 64] |= 1 << (at % 64);
                }
                let from = first + i - start;
                for (offset, &b) in text.as_bytes()[start + from..end].iter().enumerate() {
                    if b == b'\n' {
                        let at = from + offset;
                        words[at / 64] |= 1 << (at % 64);
                        count += 1;
                    }
                }
                return (Self::Dense(words), count);
            }
            offsets[count] = (first + i - start) as u16;
            count += 1;
        }
        (Self::Sparse(offsets[..count].into()), count)
    }

    fn offset(&self, mut index: usize) -> usize {
        match self {
            Self::Sparse(offsets) => offsets[index] as usize,
            Self::Dense(words) => {
                for (i, &word) in words.iter().enumerate() {
                    let count = word.count_ones() as usize;
                    if index < count {
                        let mut bits = word;
                        for _ in 0..index { bits &= bits - 1; }
                        return i * 64 + bits.trailing_zeros() as usize;
                    }
                    index -= count;
                }
                unreachable!()
            }
        }
    }

    fn before(&self, pos: usize) -> usize {
        match self {
            Self::Sparse(offsets) => offsets.partition_point(|&offset| (offset as usize) < pos),
            Self::Dense(words) => {
                let whole = words[..pos / 64].iter().map(|w| w.count_ones() as usize).sum::<usize>();
                let mask = (1u64 << (pos % 64)) - 1;
                whole + (words[pos / 64] & mask).count_ones() as usize
            }
        }
    }
}

#[derive(Clone, Debug)]
struct Block {
    end: usize,
    rows: usize,
    breaks: Breaks,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Lines(Vec<Block>);

impl Lines {
    fn base(&self, i: usize) -> (usize, usize) {
        if i == 0 { (0, 0) } else { (self.0[i - 1].end, self.0[i - 1].rows) }
    }

    pub(crate) fn len(&self) -> usize { self.base(self.0.len()).1 }

    pub(crate) fn start(&self, row: usize) -> usize {
        if row == 0 { return 0; }
        let i = self.0.partition_point(|block| block.rows < row);
        let (byte, rows) = self.base(i);
        byte + self.0[i].breaks.offset(row - rows - 1) + 1
    }

    pub(crate) fn row(&self, pos: usize) -> usize {
        let i = self.0.partition_point(|block| block.end <= pos);
        let (byte, rows) = self.base(i);
        rows + self.0.get(i).map_or(0, |block| block.breaks.before(pos - byte))
    }

    pub(crate) fn update(&mut self, text: &str, old: Range<usize>, inserted: usize) {
        let first = self.0.partition_point(|block| block.end < old.start).saturating_sub(1);
        let last = (self.0.partition_point(|block| block.end < old.end) + 2).min(self.0.len());
        let (start, mut rows) = self.base(first);
        let (end, old_rows) = self.base(last);
        let end = end - old.len() + inserted;
        let size = end - start;
        let blocks = size.div_ceil(BYTES);
        let width = size.div_ceil(blocks.max(1)).max(1);
        let mut byte = start;
        let replacement = text.as_bytes()[start..end].chunks(width).map(|chunk| {
            let (breaks, count) = Breaks::new(text, byte, byte + chunk.len());
            rows += count;
            byte += chunk.len();
            Block { end: byte, rows, breaks }
        });
        self.0.splice(first..last, replacement);
        if inserted != old.len() || rows != old_rows {
            for block in &mut self.0[first + blocks..] {
                block.end = block.end - old.len() + inserted;
                block.rows = block.rows - old_rows + rows;
            }
        }
        if self.0.capacity() > 64 && self.0.len() < self.0.capacity() / 4 { self.0.shrink_to_fit(); }
    }

    #[cfg(test)]
    pub(crate) fn storage(&self) -> (usize, usize) {
        let bytes = self.0.capacity() * size_of::<Block>() + self.0.iter().map(|block| match &block.breaks {
            Breaks::Sparse(offsets) => std::mem::size_of_val(&**offsets),
            Breaks::Dense(words) => std::mem::size_of_val(&**words),
        }).sum::<usize>();
        (bytes, self.0.len())
    }
}

#[cfg(test)]
#[path = "../test/editor_lines.rs"]
mod tests;
