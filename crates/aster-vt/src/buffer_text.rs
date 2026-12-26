use crate::{Column, Flags, Line, Point, Scroll, SelectionType, Side, Terminal};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Direction;
use alacritty_terminal::term::search::RegexSearch;
use std::ops::Range;

#[derive(Clone, Copy, Default)]
pub struct OutputFilter {
    pub invert: bool,
    pub context: u8,
}

#[derive(Default)]
pub struct VisibleLine {
    pub text: String,
    pub cells: Vec<(usize, usize)>,
}

pub struct LogicalCell {
    pub private: bool,
    pub bytes: Range<usize>,
    pub row: i32,
    pub columns: Range<usize>,
}

pub struct LogicalLine {
    pub first: i32,
    pub last: i32,
    pub text: String,
    pub cells: Vec<LogicalCell>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibleHyperlink {
    pub uri: String,
    pub id: String,
    pub segments: Vec<(usize, usize, usize)>,
}

#[derive(Clone)]
pub struct BufferMatch {
    pub line: i32,
    pub first: usize,
    pub end_line: i32,
    pub last: usize,
    pub history: usize,
    pub columns: usize,
    pub text: String,
    pub preview: Option<MatchPreview>,
    pub highlight: bool,
    coordinates: (u64, i64),
    fingerprint: u64,
}

#[derive(Clone)]
pub struct MatchPreview {
    pub text: String,
    pub highlight: Option<Range<usize>>,
}

#[derive(Clone,Copy,PartialEq)]
enum MatchText { Full, Preview, Deferred }

impl Terminal {
    pub fn logical_start(&self, mut row: i32) -> i32 {
        let top = self.term.topmost_line().0;
        let grid = self.term.grid();
        while row > top && grid[Line(row - 1)][self.term.last_column()].flags.contains(Flags::WRAPLINE) { row -= 1; }
        row
    }

    pub fn read_logical_text(&self, row: i32, text: &mut String) -> i32 {
        self.read_bounded_text(row, usize::MAX, text).unwrap()
    }

    pub fn read_bounded_text(&self, mut row: i32, mut rows: usize, text: &mut String) -> Option<i32> {
        use alacritty_terminal::term::cell::LineLength;
        text.clear();
        while row <= self.term.bottommost_line().0 {
            if rows == 0 { return None; }
            rows -= 1;
            let line = &self.term.grid()[Line(row)];
            for cell in &line[..][..line.line_length().0] {
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) { continue; }
                if !crate::protected_output::masked(cell, text) {
                    text.push(cell.c);
                    if let Some(extra) = cell.zerowidth() { text.extend(extra); }
                }
            }
            row += 1;
            if !line[self.term.last_column()].flags.contains(Flags::WRAPLINE) { break; }
        }
        Some(row)
    }

    pub fn dump_row(&self, line: i32, hidden: &[Range<usize>]) -> String {
        let mut text = String::new();
        let mut hidden = hidden.iter().peekable();
        for (column, cell) in self.term.grid()[Line(line)][..].iter().enumerate() {
            while hidden.next_if(|range| range.end <= column).is_some() {}
            if let Some(range) = hidden.peek().filter(|range| range.start <= column) {
                if range.start == column { text.push_str("[redacted]"); }
            } else if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) && !crate::protected_output::masked(cell, &mut text) { text.push(cell.c); }
        }
        text.truncate(text.trim_end().len());
        text
    }

    pub fn logical_line_at(&self, at: i32) -> Option<LogicalLine> {
        let (top, bottom) = self.buffer_lines();
        if !(top..=bottom).contains(&at) { return None; }
        let first = self.logical_start(at);
        Some(self.mapped_line(first,bottom,(first,0)..(bottom,self.size.cols)))
    }

    pub fn protected_buffer_text(&self) -> String {
        if self.protected_output.is_none() { return self.buffer_text(); }
        let (mut row, last) = self.buffer_lines();
        let mut text = String::new();
        while let Some(line) = self.logical_line_at(row) {
            text.push_str(&line.text);
            row = line.last + 1;
            if row > last { break; }
            text.push('\n');
        }
        text
    }

    pub fn hyperlink_at(&self, line: usize, column: usize) -> Option<VisibleHyperlink> {
        if line >= self.size.rows || column >= self.size.cols { return None; }
        let cell = &self.term.grid()[self.viewport_point(line, column)];
        if cell.flags.contains(crate::protected_output::PRIVATE) { return None; }
        let link = cell.hyperlink()?;
        let mut segments: Vec<(usize, usize, usize)> = Vec::new();
        self.visible(|cell| {
            if cell.cell.flags.contains(crate::protected_output::PRIVATE) || cell.cell.hyperlink().as_ref() != Some(&link) { return; }
            if let Some(last) = segments.last_mut().filter(|last| last.0 == cell.line && last.2 == cell.col) {
                last.2 += 1;
            } else { segments.push((cell.line, cell.col, cell.col + 1)); }
        });
        Some(VisibleHyperlink { uri: link.uri().to_owned(), id: link.id().to_owned(), segments })
    }

    pub fn buffer_cells(&self, first: i32, last: i32, mut visit: impl FnMut(crate::VisibleCell<'_>)) {
        use alacritty_terminal::term::cell::LineLength;
        let content = self.term.renderable_content();
        let cursor = content.cursor.point;
        for line in first.max(self.term.topmost_line().0)..=last.min(self.term.bottommost_line().0) {
            let row = &self.term.grid()[Line(line)];
            let length = if content.selection.is_some() { self.size.cols } else {
                row.line_length().0.max(if cursor.line.0 == line { cursor.column.0 } else { 0 })
            };
            for col in 0..length {
                let point = Point::new(Line(line), Column(col));
                visit(crate::VisibleCell { line: (line - first) as usize, col, cell: &row[point.column], selected: content.selection.is_some_and(|s| s.contains(point)) });
            }
        }
    }

    pub fn visible_hyperlinks(&self) -> Vec<(usize, usize, String)> {
        let mut links = Vec::new();
        let mut last = None;
        self.visible(|cell| {
            let hyperlink = cell.cell.hyperlink();
            if hyperlink != last {
                if let Some(link) = &hyperlink {
                    links.push((cell.line, cell.col, link.uri().to_owned()));
                }
                last = hyperlink;
            }
        });
        links
    }

    pub fn visible_logical_lines(&self) -> Vec<VisibleLine> {
        let mut lines = Vec::with_capacity(self.size.rows);
        let mut logical = VisibleLine::default();
        for line in 0..self.size.rows {
            let row = &self.term.grid()[self.viewport_point(line, 0).line];
            let wraps = row[Column(self.size.cols - 1)].flags.contains(Flags::WRAPLINE);
            logical.text.reserve(self.size.cols);
            logical.cells.reserve(self.size.cols);
            for col in 0..self.size.cols {
                let cell = &row[Column(col)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                logical.text.push(cell.c);
                logical.cells.push((line, col));
                if let Some(combining) = cell.zerowidth() {
                    logical.text.extend(combining);
                    logical.cells.extend(std::iter::repeat_n((line, col), combining.len()));
                }
            }
            if !wraps || line + 1 == self.size.rows {
                lines.push(std::mem::take(&mut logical));
            }
        }
        lines
    }

    pub fn buffer_chunk_start(&self, newest: i32, rows: i32, extra_rows: i32) -> i32 {
        let oldest = self.term.topmost_line().0;
        let newest = newest.min(self.term.bottommost_line().0);
        let mut first = (newest - rows + 1).max(oldest);
        let minimum = (first - extra_rows).max(oldest);
        let grid = self.term.grid();
        while first > minimum && grid[Line(first - 1)][self.term.last_column()].flags.contains(Flags::WRAPLINE) {
            first -= 1;
        }
        first
    }

    pub fn buffer_matches(&self, regex: &mut RegexSearch, from: i32, to: i32, limit: usize, scope: Option<(Point, Point)>) -> Vec<BufferMatch> {
        self.collect_matches(regex,from,to,limit,scope,MatchText::Full)
    }

    fn collect_matches(&self, regex: &mut RegexSearch, from: i32, to: i32, limit: usize, scope: Option<(Point,Point)>, format: MatchText) -> Vec<BufferMatch> {
        let from = from.max(self.term.topmost_line().0);
        let to = to.min(self.term.bottommost_line().0);
        if from > to || limit == 0 {
            return Vec::new();
        }
        let grid = self.term.grid();
        let mut start = Point::new(Line(from), Column(0));
        let mut end = Point::new(Line(to), self.term.last_column());
        if let Some((first, last)) = scope {
            let Some((first, last)) = self.inclusive_span(first, last) else { return Vec::new() };
            start = start.max(first);
            end = end.min(last);
            if start > end { return Vec::new() }
        }
        let mut last_line = None;
        let mut cached = None;
        let mut scratch = String::new();
        crate::search_matches::Matches::new(start, end, Direction::Right, &self.term, regex)
            .filter(|hit| *hit.start() >= start && *hit.end() <= end)
            .filter_map(|hit| {
                let line = hit.start().line.0;
                if scope.is_none() && last_line.replace(line) == Some(line) {
                    return None;
                }
                let end_line = hit.end().line.0;
                let read = || {
                    let mut text = if format == MatchText::Full { crate::search::row_text(&self.term,line) } else { String::new() };
                    text.truncate(text.trim_end().len());
                    (text,self.rows_fingerprint(line,end_line))
                };
                let (text,fingerprint) = if scope.is_some() {
                    let key = (line,end_line);
                    let row = cached.take().filter(|(k,_)| *k == key).unwrap_or_else(|| (key,read()));
                    let result = row.1.clone();
                    cached = Some(row);
                    result
                } else {
                    scratch.clear();
                    crate::search::push_row_text(&self.term,line,&mut scratch);
                    (scratch.trim_end().to_owned(),self.rows_fingerprint(line,end_line))
                };
                Some(BufferMatch {
                    line,
                    first: hit.start().column.0,
                    end_line,
                    last: hit.end().column.0,
                    history: grid.history_size(),
                    columns: self.size.cols,
                    text,
                    highlight: scope.is_some(),
                    preview: scope.filter(|_| format != MatchText::Deferred).map(|_| self.match_preview(hit.start(), hit.end(), start, end)),
                    coordinates: self.history_coordinates,
                    fingerprint,
                })
            })
            .take(limit)
            .collect()
    }

    pub fn filtered_command_matches(&self, regex: &mut RegexSearch, rows: std::ops::RangeInclusive<i32>, limit: usize, scope: (Point, Point), filter: OutputFilter) -> Vec<BufferMatch> {
        self.command_matches(regex,rows,limit,scope,filter,MatchText::Full)
    }

    pub fn compact_command_matches(&self, regex: &mut RegexSearch, rows: std::ops::RangeInclusive<i32>, limit: usize, scope: (Point,Point), filter: OutputFilter, defer_preview: bool) -> Vec<BufferMatch> {
        let format = if defer_preview { MatchText::Deferred } else { MatchText::Preview };
        self.command_matches(regex,rows,limit,scope,filter,format)
    }

    fn command_matches(&self, regex: &mut RegexSearch, rows: std::ops::RangeInclusive<i32>, limit: usize, scope: (Point, Point), filter: OutputFilter, format: MatchText) -> Vec<BufferMatch> {
        if !filter.invert && filter.context == 0 { return self.collect_matches(regex,*rows.start(),*rows.end(),limit,Some(scope),format); }
        let Some((start, end)) = self.inclusive_span(scope.0, scope.1) else { return Vec::new() };
        let radius = i32::from(filter.context);
        let grid = self.term.grid();
        let lower = (rows.start() - radius).max(start.line.0);
        let upper = (rows.end() + radius).min(end.line.0);
        if lower > upper || limit == 0 { return Vec::new(); }
        let from = self.buffer_chunk_start(lower, 1, 192).max(start.line.0);
        let mut to = upper;
        while to < end.line.0.min(upper + 192) && grid[Line(to)][self.term.last_column()].flags.contains(Flags::WRAPLINE) { to += 1; }
        let first = Point::new(Line(from), Column(0)).max(start);
        let last = Point::new(Line(to), self.term.last_column()).min(end);
        let mut matched = vec![None; (upper - lower + 1) as usize];
        for hit in crate::search_matches::Matches::new(first, last, Direction::Right, &self.term, regex) {
            if *hit.start() < first || *hit.end() > last { continue; }
            for line in hit.start().line.0.max(lower)..=hit.end().line.0.min(upper) {
                matched[(line - lower) as usize].get_or_insert((*hit.start(), *hit.end()));
            }
        }
        let mut results = Vec::new();
        for line in rows.rev().filter(|line| (lower..=upper).contains(line)) {
            if !((line - radius).max(lower)..=(line + radius).min(upper)).any(|near| matched[(near - lower) as usize].is_some() != filter.invert) { continue; }
            let left = Point::new(Line(line), Column(0)).max(start);
            let right = Point::new(Line(line), self.term.last_column()).min(end);
            let hit = matched[(line - lower) as usize].filter(|_| !filter.invert);
            let (a, b) = hit.map_or((left, right), |(a, b)| (a.max(left), b.min(right)));
            let preview = (format != MatchText::Deferred).then(|| {
                let mut preview = self.match_preview(&a,&b,start,end);
                if hit.is_none() { preview.highlight = None; preview.text.truncate(preview.text.trim_end().len()); }
                preview
            });
            let text = if format == MatchText::Full { crate::search::row_text(&self.term,line).trim_end().to_owned() } else { String::new() };
            results.push(BufferMatch { line, first: a.column.0, end_line: line, last: b.column.0, history: grid.history_size(), columns: self.size.cols,
                text, preview, highlight:hit.is_some(), coordinates: self.history_coordinates, fingerprint: self.rows_fingerprint(line, line) });
            if results.len() == limit { break; }
        }
        results.reverse();
        results
    }

    pub(crate) fn inclusive_span(&self, mut start: Point, mut end: Point) -> Option<(Point, Point)> {
        if start.column.0 >= self.size.cols {
            start = Point::new(start.line + 1, Column(0));
        }
        if end.column.0 == 0 {
            end = Point::new(end.line - 1, self.term.last_column());
        } else {
            end.column = Column(end.column.0.min(self.size.cols) - 1);
        }
        (start <= end).then_some((start, end))
    }

    fn match_preview(&self, hit_start: &Point, hit_end: &Point, from: Point, to: Point) -> MatchPreview {
        let line = hit_start.line;
        let first = if line == from.line { from.column.0 } else { 0 };
        let last = if line == to.line { to.column.0 + 1 } else { self.size.cols };
        let matched_last = if line == hit_end.line { hit_end.column.0 } else { self.size.cols - 1 };
        let context = hit_start.column.0.saturating_sub(32).max(first);
        let row = &self.term.grid()[line];
        let mut preview = if context > first { "…".to_owned() } else { String::new() };
        let mut highlight: Option<Range<usize>> = None;
        for col in context..(context + 128).min(last) {
            let cell = &row[Column(col)];
            if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                let byte_start = preview.len();
                preview.push(cell.c);
                preview.extend(cell.zerowidth().into_iter().flatten());
                if (hit_start.column.0..=matched_last).contains(&col) {
                    highlight.get_or_insert(byte_start..byte_start).end = preview.len();
                }
            }
        }
        let end = preview.trim_end().len().max(highlight.as_ref().map_or(0, |range| range.end));
        preview.truncate(end);
        MatchPreview { text: preview, highlight }
    }

    fn rows_fingerprint(&self, first: i32, last: i32) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hash = std::hash::DefaultHasher::new();
        for line in first..=last {
            for cell in &self.term.grid()[Line(line)][..] {
                cell.c.hash(&mut hash);
                cell.zerowidth().hash(&mut hash);
                cell.flags.contains(Flags::WRAPLINE).hash(&mut hash);
            }
        }
        hash.finish()
    }

    pub fn reveal_buffer_match(&mut self, hit: &BufferMatch, command: Option<u64>) -> bool {
        if self.size.cols != hit.columns {
            return false;
        }
        let scope = match command {
            Some(command) => {
                let Some((start, end)) = self.command_bounds(command).and_then(|(start, end)| self.inclusive_span(start, end)) else { return false };
                Some((start, end))
            }
            None => None,
        };
        let history = self.history();
        let top = self.term.topmost_line().0;
        let bottom = self.term.bottommost_line().0;
        let (epoch, scrolled) = self.history_coordinates();
        if hit.coordinates.0 != epoch { return false; }
        let Ok(line) = i32::try_from(i64::from(hit.line) + hit.coordinates.1 - scrolled) else { return false };
        let height = hit.end_line - hit.line;
        let matches = |at| {
            (top..=bottom).contains(&at)
                && at + height <= bottom
                && scope.is_none_or(|(start, end)| {
                    start <= Point::new(Line(at), Column(hit.first)) && Point::new(Line(at + height), Column(hit.last)) <= end
                })
                && self.rows_fingerprint(at, at + height) == hit.fingerprint
        };
        if !matches(line) { return false; }
        let offset = (self.size.rows as i32 / 2 - line).clamp(0, history as i32);
        self.scroll(Scroll::Delta(offset - self.display_offset() as i32));
        self.start_selection(SelectionType::Simple, Point::new(Line(line), Column(hit.first)), Side::Left);
        self.update_selection(Point::new(Line(line + height), Column(hit.last)), Side::Right);
        self.selection_from_buffer_match = true;
        true
    }
}

#[cfg(test)]
#[path = "../test/buffer_text.rs"]
mod tests;
