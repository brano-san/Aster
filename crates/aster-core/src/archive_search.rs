use aster_vt::{archive::Snapshot, search::SearchOptions};
use std::{io::{self, BufRead, BufReader}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

#[derive(Default)]
pub(crate) struct Hits {
    pub snapshot: Arc<Snapshot>,
    lines: Vec<(usize, usize)>,
    pub count: usize,
}

impl Hits {
    pub fn scan(snapshot: Snapshot, query: &str, options: SearchOptions, cancel: &AtomicBool) -> io::Result<Self> {
        let mut hits = Self { snapshot: Arc::new(snapshot), ..Default::default() };
        if hits.snapshot.is_empty() { return Ok(hits); }
        let regex = regex::Regex::new(&aster_vt::search::pattern(query, options)).map_err(io::Error::other)?;
        let mut reader = BufReader::new(hits.snapshot.reader());
        let mut bytes = Vec::new();
        let mut i = 0;
        while !cancel.load(Ordering::Acquire) {
            bytes.clear();
            if reader.read_until(b'\n', &mut bytes)? == 0 { break; }
            if bytes.last() == Some(&b'\n') { bytes.pop(); }
            let n = regex.find_iter(&String::from_utf8_lossy(&bytes)).filter(|m| !m.is_empty()).count();
            if n > 0 { hits.count += n; hits.lines.push((hits.count, i)); }
            i += 1;
        }
        drop(reader);
        Ok(hits)
    }

    pub fn line(&self, index: usize) -> Option<usize> {
        self.lines.get(self.lines.partition_point(|(end, _)| *end <= index)).map(|(_, line)| *line)
    }
}

pub fn context(snapshot: &Snapshot, target: usize) -> io::Result<String> {
    let mut text = String::new();
    for line in BufReader::new(snapshot.reader()).split(b'\n').skip(target.saturating_sub(5)).take(105) {
        let line = line?;
        text.push_str(&String::from_utf8_lossy(&line));
        text.push('\n');
    }
    Ok(text)
}

#[cfg(test)]
#[path = "../test/archive_search.rs"]
mod tests;
