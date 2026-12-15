use aster_vt::{archive::Snapshot, search::SearchOptions};
use std::{io::{self, BufRead, BufReader}, sync::{Arc, atomic::AtomicBool}};

const BLOCK: usize = 256;

enum Counts {
    Uniform(usize),
    Single(usize),
    Packed(Box<[u8; BLOCK]>),
    Wide(Box<[usize; BLOCK]>),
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
    pub fn scan(snapshot: Snapshot, query: &str, options: SearchOptions, cancel: &AtomicBool) -> io::Result<Self> {
        let mut hits = Self { snapshot: Arc::new(snapshot), ..Default::default() };
        if hits.snapshot.is_empty() { return Ok(hits); }
        let regex = regex::Regex::new(&aster_vt::search::pattern(query, options)).map_err(io::Error::other)?;
        let snapshot = hits.snapshot.clone();
        let mut reader = BufReader::new(snapshot.reader());
        let mut bytes = Vec::new();
        let mut i = 0usize;
        let mut counts = [0; BLOCK];
        let literal = (!options.regex).then(|| query.chars().count());
        while let Some(n) = crate::archive_lines::count(&mut reader, &mut bytes, &regex, literal, cancel)? {
            counts[i % BLOCK] = n;
            i += 1;
            if i.is_multiple_of(BLOCK) { hits.add_block(i - BLOCK, &counts); }
        }
        let tail = i % BLOCK;
        if tail != 0 { hits.add_block(i - tail, &counts[..tail]); }
        drop(reader);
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
        } else if let Some(offset) = values.iter().position(|&n| n == count) {
            Counts::Single(offset)
        } else if values.iter().all(|&n| n <= u8::MAX as usize) {
            let mut packed = Box::new([0; BLOCK]);
            for (dst, &n) in packed.iter_mut().zip(values) { *dst = n as u8; }
            Counts::Packed(packed)
        } else {
            let mut wide = Box::new([0; BLOCK]);
            wide[..values.len()].copy_from_slice(values);
            Counts::Wide(wide)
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
            Counts::Packed(values) => locate(&values[..], rank)?,
            Counts::Wide(values) => locate(&values[..], rank)?,
        };
        Some(block.first + offset)
    }
}

pub fn context(snapshot: &Snapshot, target: usize) -> io::Result<String> {
    let mut reader = BufReader::new(snapshot.reader());
    for _ in 0..target.saturating_sub(5) {
        if reader.skip_until(b'\n')? == 0 { return Ok(String::new()); }
    }
    let mut text = String::new();
    let mut line = Vec::new();
    for _ in 0..105 {
        if crate::archive_lines::read(&mut reader, &mut line, crate::archive_lines::LIMIT - text.len())?.is_none() { break; }
        if text.len() + line.len() >= crate::archive_lines::LIMIT { return Err(crate::archive_lines::too_long()); }
        text.push_str(std::str::from_utf8(&line).map_err(io::Error::other)?);
        text.push('\n');
    }
    Ok(text)
}

#[cfg(test)]
#[path = "../test/archive_search.rs"]
mod tests;
