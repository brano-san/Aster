use crate::secret_mask::{Patterns, PemState};
use aster_vt::buffer_text::{BufferMatch, LogicalCell, LogicalLine, MatchPreview};
use aster_vt::{Point, Terminal};
use std::ops::Range;
use std::sync::Arc;

#[cfg(test)]
thread_local! { pub(crate) static CAPTURED: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) }; }

#[cfg(test)]
thread_local! { static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[derive(Default)]
pub(crate) struct Cache {
    version: Option<(aster_vt::buffer_snapshot::BufferVersion, u64, i64)>,
    previous: Option<Arc<Snapshot>>,
}

struct Snapshot {
    line: LogicalLine,
    offsets: Vec<(i32, usize)>,
    mask: std::sync::OnceLock<PreviewMask>,
}

struct PreviewMask {
    patterns: Arc<Patterns>,
    pem: Option<Range<usize>>,
    hidden: Vec<u64>,
}

impl PreviewMask {
    fn new(line: &str, patterns: &Arc<Patterns>, pem: Option<Range<usize>>, cancelled: impl Fn() -> bool) -> Option<Self> {
        #[cfg(test)]
        SCANNED.set(SCANNED.get() + line.len());
        let mut hidden = vec![0u64; line.len().div_ceil(64)];
        patterns.visit_ranges(line, pem.clone(), |mut range| {
            if cancelled() { return Err(std::io::ErrorKind::Interrupted.into()); }
            while !range.is_empty() {
                let offset = range.start % 64;
                let len = (64 - offset).min(range.len());
                hidden[range.start / 64] |= (u64::MAX >> (64 - len)) << offset;
                range.start += len;
            }
            Ok(())
        }).ok()?;
        Some(Self { patterns: patterns.clone(), pem, hidden })
    }

    fn masked(&self, mut range: Range<usize>) -> bool {
        range.any(|byte| self.hidden[byte / 64] & (1 << (byte % 64)) != 0)
    }
}

pub(crate) struct PreviewLine {
    source: Arc<Snapshot>,
    cells: Vec<LogicalCell>,
    pem: Option<Range<usize>>,
    hits: Range<usize>,
}

pub(crate) struct Reader<'a> {
    source: Source<'a>,
    version: aster_vt::buffer_snapshot::BufferVersion,
    cancelled: &'a dyn Fn() -> bool,
}

enum Source<'a> {
    Live(&'a crate::app::Shared),
    #[cfg(test)]
    Local(&'a Terminal),
}

impl<'a> Reader<'a> {
    pub(crate) fn new(terminal: &'a crate::app::Shared, version: aster_vt::buffer_snapshot::BufferVersion, cancelled: &'a dyn Fn() -> bool) -> Self {
        Self { source: Source::Live(terminal), version, cancelled }
    }

    fn read<T>(&self, f: impl FnOnce(&Terminal) -> T) -> Option<T> {
        if (self.cancelled)() { return None; }
        let guard;
        let vt = match self.source {
            Source::Live(source) => { guard = source.lock(); &*guard }
            #[cfg(test)]
            Source::Local(vt) => vt,
        };
        (vt.buffer_version() == self.version).then(|| f(vt))
    }

    fn first(&self, mut row: i32) -> Option<i32> {
        loop {
            let from = self.read(|vt| vt.buffer_chunk_start(row, 1, 128))?;
            if row - from < 128 { return Some(from); }
            row = from;
        }
    }

    fn line(&self, first: i32, mut offsets: Option<&mut Vec<(i32, usize)>>) -> Option<LogicalLine> {
        let mut text = String::new();
        let mut next = first;
        loop {
            let carry = text.ends_with("<secret>");
            let map = (next, 0)..(next, usize::from(carry));
            let page = self.read(|vt| vt.buffer_fragment(self.version, next, 128, map))??;
            let shared = carry && page.line.cells.first().is_some_and(|cell| cell.private);
            let skip = if shared { "<secret>".len() } else { 0 };
            if let Some(ref mut pages) = offsets { pages.push((next, text.len() - skip)); }
            text.push_str(&page.line.text[skip..]);
            next = page.line.last + 1;
            if !page.wraps { return Some(LogicalLine { first, last: next - 1, text, cells: Vec::new() }); }
        }
    }

    fn advance(&self, mut at: i32, end: i32, mut pem: PemState, limit: usize) -> Option<Option<PemState>> {
        for _ in 0..limit {
            if at >= end { break; }
            let line = self.line(at, None)?;
            pem.observe(&line.text);
            at = line.last + 1;
        }
        Some((at >= end).then_some(pem))
    }
}

impl Snapshot {
    fn new(reader: &Reader<'_>, row: i32) -> Option<Self> {
        let mut offsets = Vec::new();
        let line = reader.line(reader.first(row)?, Some(&mut offsets))?;
        #[cfg(test)]
        CAPTURED.set((CAPTURED.get().0 + 1, CAPTURED.get().1));
        Some(Self { line, offsets, mask: Default::default() })
    }

    fn cells(&self, reader: &Reader<'_>, hits: &[BufferMatch]) -> Option<Vec<LogicalCell>> {
        let mut cells = Vec::new();
        let mut remaining = hits;
        while let Some(hit) = remaining.first() {
            let row = hit.line;
            let n = remaining.partition_point(|h| h.line == row);
            let ranges = &remaining[..n];
            remaining = &remaining[n..];
            let i = self.offsets.partition_point(|(start, _)| *start <= row) - 1;
            let (start, base) = self.offsets[i];
            let first = ranges.iter().map(|h| h.first.saturating_sub(32)).min()?;
            let end = ranges.iter().map(|h| h.first + 128).max()?;
            let fragment = reader.read(|vt| vt.buffer_fragment(reader.version, start, (row - start + 1) as usize, (row, first)..(row, end)))??;
            for mut cell in fragment.line.cells {
                cell.bytes.start += base;
                cell.bytes.end += base;
                cells.push(cell);
            }
        }
        Some(cells)
    }
}

impl Cache {
    #[cfg(test)]
    pub(crate) fn capture(&mut self, vt: &Terminal, coordinates: (u64, i64), hits: &[BufferMatch], cancelled: impl Fn() -> bool) -> Option<Vec<PreviewLine>> {
        self.pages(Reader { source: Source::Local(vt), version: vt.buffer_version(), cancelled: &cancelled }, coordinates, hits)
    }

    pub(crate) fn pages(&mut self, reader: Reader<'_>, coordinates: (u64, i64), hits: &[BufferMatch]) -> Option<Vec<PreviewLine>> {
        let version = (reader.version, coordinates.0, coordinates.1);
        if self.version != Some(version) {
            self.previous = None;
            self.version = Some(version);
        }
        let mut batch = Vec::new();
        let mut start = 0;
        let mut cursor = None;
        let mut state: Option<PemState> = None;
        while start < hits.len() {
            if (reader.cancelled)() { return None; }
            let row = hits[start].line;
            let source = if let Some(old) = self.previous.as_ref().filter(|s| (s.line.first..=s.line.last).contains(&row)) {
                old.clone()
            } else {
                Arc::new(Snapshot::new(&reader, row)?)
            };
            let mut end = start + 1;
            while end < hits.len() && (source.line.first..=source.line.last).contains(&hits[end].line) { end += 1; }
            let mut cells = source.cells(&reader, &hits[start..end])?;
            #[cfg(test)]
            CAPTURED.set((CAPTURED.get().0, CAPTURED.get().1 + cells.len()));
            if cells.first().zip(cells.last()).is_some_and(|(a, b)| a.row > b.row) {
                cells.sort_unstable_by_key(|cell| (cell.row, cell.columns.start));
            }
            let line = &source.line;
            if let Some(row) = cursor.filter(|&row| row <= line.first) {
                if let Some(pem) = state {
                    state = reader.advance(row, line.first, pem, usize::MAX)?;
                }
            } else {
                let (at, inside) = reader.read(|vt| vt.pem_checkpoint(line.first))?;
                state = reader.advance(at, line.first, PemState::checkpoint(inside), crate::secret_mask::SCAN_LIMIT)?;
            }
            let pem = state.as_mut().map_or_else(|| PemState::unknown().observe(&line.text), |pem| pem.observe(&line.text));
            cursor = Some(line.last + 1);
            batch.push(PreviewLine { source, cells, pem, hits: start..end });
            start = end;
        }
        if let Some(item) = batch.first() {
            self.previous = (item.source.line.first < item.source.line.last).then(|| item.source.clone());
        }
        Some(batch)
    }
}

pub(crate) fn apply(batch: Vec<PreviewLine>, patterns: &Arc<Patterns>, hits: &mut [BufferMatch], scope: Option<(Point, Point)>, cancelled: impl Fn() -> bool) -> Option<()> {
    for PreviewLine { source, cells, pem, hits: group } in batch {
        if cancelled() { return None; }
        let line = &source.line;
        let rows = &hits[group.clone()];
        let (a, b) = (rows[0].line, rows[rows.len() - 1].line);
        let start = cells.partition_point(|c| c.row < a.min(b));
        let end = cells.partition_point(|c| c.row <= a.max(b));
        if line.first < line.last && source.mask.get().is_none() {
            let mask = PreviewMask::new(&line.text, patterns, pem.clone(), &cancelled)?;
            let _ = source.mask.set(mask);
        }
        let cached = source.mask.get().filter(|mask| Arc::ptr_eq(patterns, &mask.patterns) && mask.pem == pem);
        let spans = if cached.is_none() { patterns.window_spans(&line.text, pem, &cells[start..end]) } else { Vec::new() };
        for hit in &mut hits[group] {
            let first = scope.filter(|(a, _)| a.line.0 == hit.line).map_or(0, |(a, _)| a.column.0);
            let last = scope.filter(|(_, b)| b.line.0 == hit.line).map_or(hit.columns, |(_, b)| b.column.0);
            let highlight = hit.preview.as_ref().is_some_and(|p| p.highlight.is_some());
            let mut preview = MatchPreview { text: String::new(), highlight: None };
            let start = hit.first.saturating_sub(32).max(first);
            if start > first { preview.text.push('…'); }
            let end = (start + 128).min(last);
            let offset = |col| cells.partition_point(|c| (c.row, c.columns.start) < (hit.line, col));
            for cell in &cells[offset(start)..offset(end.max(start))] {
                let before = preview.text.len();
                let i = spans.partition_point(|s| s.end <= cell.bytes.start);
                if cell.private || cached.is_some_and(|mask| mask.masked(cell.bytes.clone())) || spans.get(i).is_some_and(|s| s.start < cell.bytes.end) {
                    preview.text.push('•');
                } else {
                    preview.text.push_str(&line.text[cell.bytes.clone()]);
                }
                if highlight && cell.columns.start >= hit.first && (hit.end_line > hit.line || cell.columns.start <= hit.last) {
                    preview.highlight.get_or_insert(before..before).end = preview.text.len();
                }
            }
            hit.preview = Some(preview);
        }
    }
    Some(())
}

#[cfg(test)]
#[path = "../test/search_previews.rs"]
mod tests;
