use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::term::cell::{Flags, LineLength};
use alacritty_terminal::term::search::{RegexIter, RegexSearch};
use alacritty_terminal::term::Term;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

pub fn pattern(query: &str, options: SearchOptions) -> String {
    let body = if options.regex { query.to_owned() } else { escape(query) };
    let body = if options.whole_word { format!(r"(?-u:\b)(?:{body})(?-u:\b)") } else { body };
    if options.case_sensitive {
        format!("(?-i){body}")
    } else {
        format!("(?i){body}")
    }
}

pub fn compile(query: &str, options: SearchOptions) -> Result<RegexSearch, String> {
    RegexSearch::new(&pattern(query, options)).map_err(|e| e.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Span {
    pub start: (i64, usize),
    pub end: (i64, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisibleMatch {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub current: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchStatus {
    pub current: Option<usize>,
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchOverview {
    pub rows: Vec<usize>,
    pub current_row: Option<usize>,
    pub total_lines: usize,
    pub viewport_start: usize,
    pub viewport_rows: usize,
}

const OVERVIEW_LIMIT: usize = 10_000;

fn next_generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
#[cfg(test)]
std::thread_local!(static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
pub struct Search {
    pub(crate) command: Option<u64>,
    scope: Option<Span>,
    pub(crate) building: bool,
    pub(crate) preview: Vec<Span>,
    regex: RegexSearch,
    pub(crate) scrolled: i64,
    pub(crate) generation: u64,
    history: Vec<Span>,
    screen: Vec<Span>,
    indexed_top: Option<i64>,
    overview_rows: Option<Vec<usize>>,
    current: Option<Span>,
    pub(crate) dirty: bool,
}

pub(crate) fn row_text<T>(term: &Term<T>, line: i32) -> String {
    let mut s = String::with_capacity(term.columns());
    push_row_text(term, line, &mut s);
    s
}

pub(crate) fn push_row_text<T>(term: &Term<T>, line: i32, out: &mut String) {
    let row = &term.grid()[Line(line)];
    let len = row.line_length().0.min(term.columns());
    for cell in row[..].iter().take(len) {
        if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            out.push(cell.c);
        }
    }
}

impl Search {
    pub fn new(regex: RegexSearch) -> Self {
        Self { regex, command: None, scope: None, building: false, preview: Vec::new(), generation: next_generation(), scrolled: 0, history: Vec::new(), screen: Vec::new(), indexed_top: None, overview_rows: None, current: None, dirty: true }
    }

    pub(crate) fn reset_index(&mut self) {
        self.generation = next_generation();
        self.overview_rows = None;
        self.building = false;
        self.history.clear();
        self.preview.clear();
        self.screen.clear();
        self.indexed_top = None;
        self.current = None;
        self.dirty = true;
    }

    fn line_of(&self, abs: i64) -> i32 {
        (abs - self.scrolled) as i32
    }

    pub(crate) fn set_scope(&mut self, bounds: Option<(Point, Point)>) {
        let point = |p: Point| (i64::from(p.line.0) + self.scrolled, p.column.0);
        let scope = bounds.map(|(first, last)| Span { start: point(first), end: point(last) });
        if self.scope != scope {
            self.scope = scope;
            let inside = |hit: &Span| scope.is_some_and(|s| hit.start >= s.start && hit.end <= s.end);
            self.history.retain(inside);
            self.screen.retain(inside);
            self.preview.retain(inside);
            self.current = self.current.filter(inside);
            self.dirty = true;
        }
    }

    fn scan<T>(&mut self, term: &Term<T>, from: i32, to: i32) -> Vec<Span> {
        if from > to {
            return Vec::new();
        }
        let mut start = Point::new(Line(from), Column(0));
        let mut end = Point::new(Line(to), term.last_column());
        if self.command.is_some() {
            let Some(scope) = self.scope else { return Vec::new() };
            start = start.max(Point::new(Line(self.line_of(scope.start.0)), Column(scope.start.1)));
            end = end.min(Point::new(Line(self.line_of(scope.end.0)), Column(scope.end.1)));
            if end < start { return Vec::new(); }
        }
        let scrolled = self.scrolled;
        RegexIter::new(start, end, Direction::Right, term, &mut self.regex)
            .filter(|m| self.command.is_none() || (*m.start() >= start && *m.end() <= end))
            .map(|m| Span { start: (m.start().line.0 as i64 + scrolled, m.start().column.0), end: (m.end().line.0 as i64 + scrolled, m.end().column.0) })
            .collect()
    }

    pub fn refresh<T>(&mut self, term: &Term<T>) {
        if self.building || !self.dirty {
            return;
        }
        self.dirty = false;
        self.overview_rows = None;
        let history = term.grid().history_size() as i64;
        let oldest_line = -(history as i32);
        let screen_top = self.scrolled;
        let topmost = screen_top - history;
        let from = match self.indexed_top {
            Some(t) => t.max(topmost),
            None => {
                self.history.clear();
                topmost
            }
        };
        let mut first = self.line_of(from);
        while first > oldest_line && term.grid()[Line(first - 1)][term.last_column()].flags.contains(Flags::WRAPLINE) {
            first -= 1;
        }
        let boundary = screen_top + i64::from(first);
        self.history.retain(|s| s.start.0 >= topmost && s.end.0 < boundary);
        let mut fresh = self.scan(term, first, term.bottommost_line().0);
        let split = fresh.partition_point(|s| s.end.0 < screen_top);
        self.screen = fresh.split_off(split);
        if self.history.is_empty() { self.history = fresh; } else { self.history.extend(fresh); }
        self.indexed_top = Some(screen_top);
        if let Some(c) = self.current {
            if self.position(c).is_none() {
                self.current = None;
            }
        }
    }

    pub(crate) fn add_chunk(&mut self, mut spans: Vec<Span>, end: i64, preview: bool, indexed_top: i64) {
        if preview {
            self.preview.extend(spans);
        } else {
            let at = spans.partition_point(|span| span.end.0 < indexed_top);
            self.screen.extend_from_slice(&spans[at..]);
            if self.history.is_empty() {
                spans.truncate(at);
                self.history = spans;
            } else {
                self.history.extend_from_slice(&spans[..at]);
            }
            self.preview.retain(|span| span.end.0 > end);
        }
    }

    pub(crate) fn finish_build(&mut self, indexed_top: i64) {
        self.preview.clear();
        self.indexed_top = Some(indexed_top);
        self.building = false;
        if self.current.is_some_and(|c| self.position(c).is_none()) { self.current = None; }
    }

    fn groups(&self) -> [&[Span]; 3] {
        [&self.history, &self.screen, &self.preview]
    }

    fn position(&self, current: Span) -> Option<usize> {
        let mut offset = 0;
        for group in self.groups() {
            if let Ok(index) = group.binary_search(&current) { return Some(offset + index); }
            offset += group.len();
        }
        None
    }

    fn all(&self) -> impl DoubleEndedIterator<Item = Span> + '_ {
        self.history.iter().chain(self.screen.iter()).chain(self.preview.iter()).copied()
    }

    pub fn status(&self) -> SearchStatus {
        let count = self.history.len() + self.screen.len() + self.preview.len();
        let current = self.current.and_then(|c| self.position(c)).map(|i| i + 1);
        SearchStatus { current, count }
    }

    pub fn step(&mut self, older: bool) -> Option<Point> {
        let count = self.history.len() + self.screen.len() + self.preview.len();
        if count == 0 {
            self.current = None;
            return None;
        }
        let newest = || self.all().next_back();
        let next = match (self.current, older) {
            (None, _) => newest(),
            (Some(c), true) => self.groups().into_iter().rev().find_map(|group| {
                let at = group.partition_point(|s| s.start < c.start);
                at.checked_sub(1).map(|i| group[i])
            }).or_else(newest),
            (Some(c), false) => self.groups().into_iter().find_map(|group| {
                group.get(group.partition_point(|s| s.start <= c.start)).copied()
            }).or_else(|| self.all().next()),
        }?;
        self.current = Some(next);
        Some(Point::new(Line(self.line_of(next.start.0)), Column(next.start.1)))
    }

    pub fn visible(&self, display_offset: usize, rows: usize, cols: usize) -> Vec<VisibleMatch> {
        let top = self.scrolled - display_offset as i64;
        let bottom = top + rows as i64 - 1;
        let mut out = Vec::new();
        for s in self.groups().into_iter().flat_map(|group| {
            let first = group.partition_point(|s| s.end.0 < top);
            group[first..].iter().take_while(|s| s.start.0 <= bottom).copied()
        }) {
            #[cfg(test)]
            VISITS.with(|n| n.set(n.get() + 1));
            let current = self.current == Some(s);
            for abs in s.start.0.max(top)..=s.end.0.min(bottom) {
                let start = if abs == s.start.0 { s.start.1 } else { 0 };
                let end = if abs == s.end.0 { s.end.1 + 1 } else { cols };
                out.push(VisibleMatch { line: (abs - top) as usize, start, end, current });
            }
        }
        out
    }

    pub(crate) fn overview(&mut self, history: usize, offset: usize, screen_rows: usize) -> SearchOverview {
        let first = self.scrolled - history as i64;
        let total_lines = history + screen_rows;
        let current_row = self.current.and_then(|span| usize::try_from(span.start.0 - first).ok()).filter(|&row| row < total_lines);
        let rows = if let Some(rows) = &self.overview_rows { rows.clone() } else {
            let rows = self.collect_rows(first, total_lines);
            if !self.building { self.overview_rows = Some(rows.clone()); }
            rows
        };
        SearchOverview { rows, current_row, total_lines, viewport_start: history.saturating_sub(offset), viewport_rows: screen_rows }
    }

    fn collect_rows(&self, first: i64, total_lines: usize) -> Vec<usize> {
        let mut rows = Vec::with_capacity((self.history.len() + self.screen.len()).min(OVERVIEW_LIMIT));
        let mut next = 0;
        for span in self.all() {
            let start = (span.start.0 - first).max(0) as usize;
            let end = (span.end.0 - first + 1).max(0) as usize;
            rows.extend((start.max(next)..end.min(total_lines)).take(OVERVIEW_LIMIT - rows.len()));
            if rows.len() == OVERVIEW_LIMIT { break; }
            next = end.max(next);
        }
        rows
    }

    pub(crate) fn select_nearest(&mut self, row: usize, history: usize) -> bool {
        let absolute = self.scrolled - history as i64 + row as i64;
        self.current = [&self.history[..], &self.screen[..], &self.preview[..]].into_iter().flat_map(|spans| {
            let at = spans.partition_point(|span| span.start.0 < absolute);
            [at.checked_sub(1).and_then(|prev| spans.get(prev)), spans.get(at)].into_iter().flatten()
        }).min_by_key(|span| {
            let distance = if absolute < span.start.0 { span.start.0 - absolute } else { (absolute - span.end.0).max(0) };
            (distance, span.start)
        }).copied();
        self.current.is_some()
    }

    pub fn marks(&self, history: usize, rows: usize) -> Vec<(f32, bool)> {
        let topmost = self.scrolled - history as i64;
        let total = (history + rows).max(1) as f32;
        self.all().map(|s| (((s.start.0 - topmost) as f32 + 0.5) / total, self.current == Some(s))).collect()
    }

    pub fn current_point(&self) -> Option<Point> {
        self.current.map(|c| Point::new(Line(self.line_of(c.start.0)), Column(c.start.1)))
    }
}

#[cfg(test)]
#[path = "../test/search.rs"]
mod tests;
