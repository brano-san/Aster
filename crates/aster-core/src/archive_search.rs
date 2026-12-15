use aster_vt::{archive::Snapshot, search::SearchOptions};
use std::{io::{self, BufRead, BufReader}, sync::{Arc, atomic::AtomicBool}};

const BLOCK: usize = 256;

enum Counts {
    Uniform(usize),
    Single(usize),
    Pair { first: u8, last: u8, split: usize },
    Indexed(Box<Index>),
    Packed(Box<[u8; BLOCK]>),
    Wide(Box<[usize; BLOCK]>),
}

struct Index {
    packed: Option<Box<[u8; BLOCK]>>,
    ends: Box<[(u8, usize)]>,
}

impl Index {
    fn line(&self, rank: usize) -> Option<usize> {
        let i = self.ends.partition_point(|&(_, end)| end <= rank);
        if let Some(packed) = &self.packed {
            let (start, base) = if i == 0 { (0, 0) } else {
                let (at, end) = self.ends[i - 1];
                (usize::from(at) + 1, end)
            };
            let stop = self.ends.get(i).map_or(BLOCK, |&(at, _)| at.into());
            if let Some(offset) = locate(&packed[start..stop], rank - base) { return Some(start + offset); }
        }
        self.ends.get(i).map(|&(at, _)| at.into())
    }
}

impl Counts {
    fn for_block(values: &[usize]) -> Self {
        let mut active = values.iter().enumerate().filter(|&(_, &n)| n != 0);
        let (first, &split) = active.next().unwrap();
        let Some((last, _)) = active.next() else { return Self::Single(first) };
        let used = 2 + active.count();
        if used == 2 { return Self::Pair { first: first as u8, last: last as u8, split }; }
        let wide = values.iter().filter(|&&n| n > u8::MAX as usize).count();
        let sparse = size_of::<Index>() + used * size_of::<(u8, usize)>();
        let mixed = if wide == 0 { BLOCK } else { BLOCK + size_of::<Index>() + wide * size_of::<(u8, usize)>() };
        if sparse.min(mixed) >= size_of::<[usize; BLOCK]>() {
            let mut data = Box::new([0; BLOCK]);
            data[..values.len()].copy_from_slice(values);
            return Self::Wide(data);
        }
        let mut packed = (mixed <= sparse).then(|| Box::new([0; BLOCK]));
        let mut ends = Vec::with_capacity(if packed.is_some() { wide } else { used });
        let mut sum = 0;
        for (i, &n) in values.iter().enumerate() {
            sum += n;
            if n == 0 { continue; }
            if let (Some(bytes), Ok(byte)) = (&mut packed, u8::try_from(n)) {
                bytes[i] = byte;
            } else {
                ends.push((i as u8, sum));
            }
        }
        if ends.is_empty() { return Self::Packed(packed.unwrap()); }
        Self::Indexed(Box::new(Index { packed, ends: ends.into_boxed_slice() }))
    }
}

struct Block {
    first: usize,
    end: usize,
    counts: Counts,
}

fn locate(values: &[impl Copy + Into<usize>], mut rank: usize) -> Option<usize> {
    values.iter().position(|&value| {
        let n = value.into();
        if rank < n { return true; }
        rank -= n;
        false
    })
}

#[derive(Default)]
pub(crate) struct Hits {
    pub snapshot: Arc<Snapshot>,
    lines: Vec<Block>,
    pub count: usize,
    pub failure: Option<String>,
}

impl Hits {
    #[cfg(test)]
    pub fn scan(snapshot: Snapshot, query: &str, options: SearchOptions, cancel: &AtomicBool) -> io::Result<Self> {
        Self::scan_compiled(snapshot, query, options, cancel, regex::Regex::new(&aster_vt::search::pattern(query, options)).as_ref())
    }

    pub(crate) fn scan_compiled(snapshot: Snapshot, query: &str, options: SearchOptions, cancel: &AtomicBool, compiled: Result<&regex::Regex, &regex::Error>) -> io::Result<Self> {
        let mut hits = Self { snapshot: Arc::new(snapshot), ..Default::default() };
        if hits.snapshot.is_empty() { return Ok(hits); }
        let regex = compiled.map_err(|error| io::Error::other(error.to_string()))?;
        let snapshot = hits.snapshot.clone();
        let mut reader = BufReader::new(snapshot.reader());
        let mut bytes = Vec::new();
        let mut i = 0usize;
        let mut counts = [0; BLOCK];
        let literal = (!options.regex).then(|| query.chars().count());
        let ascii = (!options.regex && !options.whole_word && query.is_ascii() && (1..=16).contains(&query.len()))
            .then_some((query.as_bytes(), options.case_sensitive));
        while let Some(n) = crate::archive_lines::count(&mut reader, &mut bytes, regex, literal, ascii, cancel)? {
            counts[i % BLOCK] = n;
            i += 1;
            if i.is_multiple_of(BLOCK) { hits.add_block(i - BLOCK, &counts); }
        }
        let tail = i % BLOCK;
        if tail != 0 { hits.add_block(i - tail, &counts[..tail]); }
        drop(reader);
        if hits.count == 0 { return Ok(Self::default()); }
        Ok(hits)
    }

    fn add_block(&mut self, first: usize, values: &[usize]) {
        let count = values.iter().sum::<usize>();
        if count == 0 { return; }
        self.count += count;
        let counts = if values.iter().all(|&n| n == values[0]) {
            let start = self.lines.len().checked_sub(2).map_or(0, |i| self.lines[i].end);
            if let Some(last) = self.lines.last_mut() {
                if matches!(last.counts, Counts::Uniform(n) if n == values[0] && last.first + (last.end - start) / n == first) {
                    last.end = self.count;
                    return;
                }
            }
            Counts::Uniform(values[0])
        } else {
            Counts::for_block(values)
        };
        self.lines.push(Block { first, end: self.count, counts });
    }

    pub fn line(&self, index: usize) -> Option<usize> {
        let i = self.lines.partition_point(|block| block.end <= index);
        let block = self.lines.get(i)?;
        let rank = index - i.checked_sub(1).map_or(0, |j| self.lines[j].end);
        let offset = match &block.counts {
            Counts::Uniform(n) => rank / n,
            Counts::Single(offset) => *offset,
            Counts::Pair { first, last, split } => usize::from(if rank < *split { *first } else { *last }),
            Counts::Indexed(index) => index.line(rank)?,
            Counts::Packed(values) => locate(&values[..], rank)?,
            Counts::Wide(values) => locate(&values[..], rank)?,
        };
        Some(block.first + offset)
    }
}

pub fn context(snapshot: &Snapshot, target: usize) -> io::Result<String> {
    context_cancellable(snapshot, target, || false)
}

pub fn context_cancellable(snapshot: &Snapshot, target: usize, cancelled: impl Fn() -> bool) -> io::Result<String> {
    let start = target.saturating_sub(5);
    let reader = snapshot.reader_from_line_cancellable(start, cancelled);
    read_context(BufReader::new(reader), target - start)
}

fn read_context(mut reader: impl BufRead, target: usize) -> io::Result<String> {
    use crate::archive_lines::LIMIT;
    use std::io::Read;
    let mut text = Vec::new();
    let mut line = Vec::new();
    let before = target.min(5);
    for index in 0..105 {
        line.clear();
        let limit = if index > before { LIMIT - text.len() } else { LIMIT };
        if limit == 0 { break; }
        let size = reader.by_ref().take(limit as u64).read_until(b'\n', &mut line)?;
        if size == 0 { break; }
        if line.last() != Some(&b'\n') {
            if size == limit {
                if index > before { break; }
                if index == before { return Err(crate::archive_lines::too_long()); }
                reader.skip_until(b'\n')?;
                text.clear();
                continue;
            }
            line.push(b'\n');
        }
        while text.len() + line.len() > LIMIT {
            let end = text.iter().position(|&b| b == b'\n').unwrap();
            text.drain(..=end);
        }
        text.extend_from_slice(&line);
    }
    String::from_utf8(text).map_err(io::Error::other)
}

#[cfg(test)]
#[path = "../test/archive_search.rs"]
mod tests;
