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
    version: Option<(u64, u64, i64)>,
    previous: Option<Arc<Snapshot>>,
}

struct Snapshot {
    line: LogicalLine,
    offsets: Vec<usize>,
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

impl Snapshot {
    fn new(vt: &Terminal, first: i32, cancelled: &impl Fn() -> bool) -> Option<Self> {
        let mut text = String::new();
        let last = vt.read_logical_text(first, &mut text) - 1;
        if last < first || cancelled() { return None; }
        let mut offsets = vec![0; (last - first + 1) as usize];
        let mut valid = true;
        if last > first {
            let mut size = 0;
            vt.buffer_cells(first, last, |cell| {
                if cell.col == 0 { offsets[cell.line] = size; }
                if size >= text.len() && cell.line + 1 == offsets.len() { return; }
                let flags = cell.cell.flags;
                if !aster_vt::Flags::all().contains(flags) { valid = false; }
                if flags.intersects(aster_vt::Flags::WIDE_CHAR_SPACER | aster_vt::Flags::LEADING_WIDE_CHAR_SPACER) { return; }
                size += cell.cell.c.len_utf8();
                if let Some(marks) = cell.cell.zerowidth() { size += marks.iter().map(|c| c.len_utf8()).sum::<usize>(); }
            });
            valid &= size == text.len();
        }
        let line = if valid {
            LogicalLine { first, last, text, cells: Vec::new() }
        } else {
            offsets.clear();
            vt.logical_line_at(first)?
        };
        #[cfg(test)]
        CAPTURED.set((CAPTURED.get().0 + 1, CAPTURED.get().1 + line.cells.len()));
        Some(Self { line, offsets, mask: Default::default() })
    }

    fn cells(&self, vt: &Terminal, hits: &[BufferMatch], cells: &mut Vec<LogicalCell>) -> bool {
        if self.offsets.is_empty() { return true; }
        let mut remaining = hits;
        while let Some(hit) = remaining.first() {
            let row = hit.line;
            let n = remaining.partition_point(|h| h.line == row);
            let ranges = &remaining[..n];
            remaining = &remaining[n..];
            let offset = self.offsets[(row - self.line.first) as usize];
            if !self.line.text.is_char_boundary(offset) { return false; }
            let mut at = 0;
            if !crate::secret_mask::mapped_cells(vt, &self.line.text, row, row, offset, |_, col| {
                while at < ranges.len() && ranges[at].first + 128 <= col { at += 1; }
                at < ranges.len() && col >= ranges[at].first.saturating_sub(32)
            }, cells) { return false; }
        }
        true
    }
}

impl Cache {
    pub(crate) fn capture(&mut self, vt: &Terminal, coordinates: (u64, i64), hits: &[BufferMatch], cancelled: impl Fn() -> bool) -> Option<Vec<PreviewLine>> {
        let version = (vt.seq(), coordinates.0, coordinates.1);
        if self.version != Some(version) {
            self.previous = None;
            self.version = Some(version);
        }
        let mut batch = Vec::new();
        let mut start = 0;
        let mut cursor = None;
        let mut state: Option<PemState> = None;
        let mut gap = String::new();
        while start < hits.len() {
            if cancelled() { return None; }
            let row = hits[start].line;
            let mut source = if let Some(old) = self.previous.as_ref().filter(|s| (s.line.first..=s.line.last).contains(&row)) {
                old.clone()
            } else {
                Arc::new(Snapshot::new(vt, vt.logical_start(row), &cancelled)?)
            };
            let mut end = start + 1;
            while end < hits.len() && (source.line.first..=source.line.last).contains(&hits[end].line) { end += 1; }
            let mut cells = Vec::new();
            if !source.cells(vt, &hits[start..end], &mut cells) {
                cells.clear();
                let line = vt.logical_line_at(row)?;
                #[cfg(test)]
                CAPTURED.set((CAPTURED.get().0 + 1, CAPTURED.get().1 + line.cells.len()));
                source = Arc::new(Snapshot { line, offsets: Vec::new(), mask: Default::default() });
            }
            #[cfg(test)]
            CAPTURED.set((CAPTURED.get().0, CAPTURED.get().1 + cells.len()));
            if cells.first().zip(cells.last()).is_some_and(|(a, b)| a.row > b.row) {
                cells.sort_unstable_by_key(|cell| (cell.row, cell.columns.start));
            }
            let line = &source.line;
            if let Some(row) = cursor.filter(|&row| row <= line.first) {
                if let Some(pem) = &mut state {
                    let mut at = row;
                    while at < line.first {
                        if cancelled() { return None; }
                        at = vt.read_logical_text(at, &mut gap);
                        pem.observe(&gap);
                    }
                }
            } else {
                state = crate::secret_mask::preview_state(vt, line.first);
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
        let cells = if source.offsets.is_empty() { &line.cells } else { &cells };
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
