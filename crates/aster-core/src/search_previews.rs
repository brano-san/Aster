use crate::secret_mask::{Patterns, PemState};
use aster_vt::buffer_text::{BufferMatch, LogicalLine, MatchPreview};
use aster_vt::{Point, Terminal};
use std::ops::Range;

pub(crate) struct PreviewLine {
    line: LogicalLine,
    pem: Option<Range<usize>>,
    hits: Range<usize>,
}

pub(crate) fn capture(vt: &Terminal, hits: &[BufferMatch], cancelled: impl Fn() -> bool) -> Option<Vec<PreviewLine>> {
    let mut batch = Vec::new();
    let mut start = 0;
    let mut cursor = None;
    let mut state: Option<PemState> = None;
    let mut gap = String::new();
    while start < hits.len() {
        if cancelled() { return None; }
        let line = vt.logical_line_at(hits[start].line)?;
        let mut end = start + 1;
        while end < hits.len() && (line.first..=line.last).contains(&hits[end].line) { end += 1; }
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
        batch.push(PreviewLine { line, pem, hits: start..end });
        start = end;
    }
    Some(batch)
}

pub(crate) fn apply(batch: Vec<PreviewLine>, patterns: &Patterns, hits: &mut [BufferMatch], scope: Option<(Point, Point)>, cancelled: impl Fn() -> bool) -> Option<()> {
    for PreviewLine { line, pem, hits: group } in batch {
        if cancelled() { return None; }
        let spans = patterns.observed_spans(&line.text, pem);
        for hit in &mut hits[group] {
            let first = scope.filter(|(a, _)| a.line.0 == hit.line).map_or(0, |(a, _)| a.column.0);
            let last = scope.filter(|(_, b)| b.line.0 == hit.line).map_or(hit.columns, |(_, b)| b.column.0);
            let highlight = hit.preview.as_ref().is_some_and(|p| p.highlight.is_some());
            let mut preview = MatchPreview { text: String::new(), highlight: None };
            let start = hit.first.saturating_sub(32).max(first);
            if start > first { preview.text.push('…'); }
            let end = (start + 128).min(last);
            let offset = |col| line.cells.partition_point(|c| (c.row, c.columns.start) < (hit.line, col));
            for cell in &line.cells[offset(start)..offset(end.max(start))] {
                let before = preview.text.len();
                let i = spans.partition_point(|s| s.end <= cell.bytes.start);
                if cell.private || spans.get(i).is_some_and(|s| s.start < cell.bytes.end) {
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
