use crate::search_history::{Group,History};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::term::cell::{Flags, LineLength};
use alacritty_terminal::term::search::RegexSearch;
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

#[derive(Clone,Debug)]
pub struct Ruler {
    pub version: u64,
    pub rows: std::sync::Arc<[usize]>,
}

impl Ruler {
    pub(crate) fn new(rows: Vec<usize>) -> Self {
        Self { version: next_generation(), rows: rows.into() }
    }
}

#[derive(Clone,Debug)]
pub struct SearchRuler {
    pub index: Ruler,
    pub current_row: Option<usize>,
    pub total_lines: usize,
    pub viewport_start: usize,
    pub viewport_rows: usize,
}

const OVERVIEW_LIMIT: usize = 10_000;
const HEAD_ROWS: i32 = 32;

fn next_generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
#[cfg(test)]
std::thread_local!(static SCAN_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
#[cfg(test)]
std::thread_local!(static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
#[cfg(test)]
std::thread_local!(static ROW_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

pub struct Search {
    pub(crate) command: Option<u64>,
    scope: Option<Span>,
    pub(crate) building: bool,
    pub(crate) preview: Vec<Span>,
    regex: RegexSearch,
    pub(crate) scrolled: i64,
    pub(crate) generation: u64,
    pub(crate) history: History,
    pub(crate) screen: Vec<Span>,
    indexed_top: Option<i64>,
    literal_overlap: Option<usize>,
    repeated: bool,
    wrapped_until: Option<i64>,
    head: Option<i64>,
    overview_rows: Option<Ruler>,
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

#[cfg(test)]
std::thread_local!(static PREVIEW_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

fn preview_complete(span: &Span, end: i64) -> bool {
    #[cfg(test)]
    PREVIEW_CHECKS.set(PREVIEW_CHECKS.get()+1);
    span.end.0 <= end
}

impl Search {
    pub fn new(regex: RegexSearch) -> Self {
        Self { regex, command: None, scope: None, building: false, preview: Vec::new(), generation: next_generation(), scrolled: 0, history: History::default(), screen: Vec::new(), indexed_top: None, literal_overlap: None, repeated: false, wrapped_until: None, head: None, overview_rows: None, current: None, dirty: true }
    }

    pub(crate) fn for_query(regex: RegexSearch, query: &str, options: SearchOptions) -> Self {
        let mut search = Self::new(regex);
        search.literal_overlap = crate::search_literal::overlap(query,options);
        search.repeated = search.literal_overlap.is_some() && query.as_bytes().windows(2).all(|p| p[0] == p[1]);
        search
    }

    pub(crate) fn reset_index(&mut self) {
        self.generation = next_generation();
        self.overview_rows = None;
        self.building = false;
        self.history.clear();
        self.preview.clear();
        self.screen.clear();
        self.indexed_top = None;
        self.wrapped_until = None;
        self.head = None;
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
            self.overview_rows = None;
            self.scope = scope;
            let inside = |hit: &Span| scope.is_some_and(|s| hit.start >= s.start && hit.end <= s.end);
            if let Some(bounds) = scope { self.history.trim(bounds.start,bounds.end); } else { self.history.clear(); }
            self.screen.retain(inside);
            self.preview.retain(inside);
            self.current = self.current.filter(inside);
            self.dirty = true;
        }
    }

    fn literal_start<T>(&self, term: &Term<T>, first: i32) -> Option<Point> {
        let overlap = self.literal_overlap?;
        if self.command.is_some() || self.indexed_top.is_none() { return None; }
        if first <= term.topmost_line().0 || !term.grid()[Line(first-1)][term.last_column()].flags.contains(Flags::WRAPLINE) { return None; }
        let history = Group::History(&self.history);
        let last = history.len().checked_sub(1).and_then(|i| history.get(i)).map(|span| span.end);
        let mut start = Point::new(Line(first),Column(0));
        for _ in 0..overlap {
            let mut prev = start;
            if prev.column.0 == 0 {
                if prev.line <= term.topmost_line() { break; }
                prev.line.0 -= 1;
                prev.column = term.last_column();
                if !term.grid()[prev].flags.contains(Flags::WRAPLINE) { break; }
            } else { prev.column.0 -= 1; }
            if last == Some((self.scrolled + i64::from(prev.line.0),prev.column.0)) { break; }
            let cell = &term.grid()[prev];
            if !cell.c.is_ascii() || cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) { return None; }
            start = prev;
        }
        Some(start)
    }

    fn scan<T>(&mut self, term: &Term<T>, mut start: Point, to: i32) {
        let from = start.line.0;
        self.screen.clear();
        if from > to { return; }
        #[cfg(test)]
        SCAN_ROWS.with(|n| n.set((to - from + 1) as usize));
        let mut end = Point::new(Line(to), term.last_column());
        if self.command.is_some() {
            let Some(scope) = self.scope else { return };
            start = start.max(Point::new(Line(self.line_of(scope.start.0)), Column(scope.start.1)));
            end = end.min(Point::new(Line(self.line_of(scope.end.0)), Column(scope.end.1)));
            if end < start { return; }
        }
        let scrolled = self.scrolled;
        for found in crate::search_matches::Matches::new(start, end, Direction::Right, term, &mut self.regex) {
            if self.command.is_some() && (*found.start() < start || *found.end() > end) { continue; }
            let point = |p: &Point| (i64::from(p.line.0) + scrolled,p.column.0);
            let span = Span { start: point(found.start()), end: point(found.end()) };
            if span.end.0 < scrolled { self.history.push(span,term.columns()); }
            else { self.screen.push(span); }
        }
    }

    fn repair_prefix<T>(&mut self, term: &Term<T>, oldest: i64, edge: i64) -> Option<Point> {
        if self.command.is_some() || self.indexed_top.is_none() { return None; }
        let group = Group::History(&self.history);
        let dropped = group.partition_point(|s| s.start.0 < oldest);
        if dropped == 0 || group.get(dropped-1)?.end.0 < oldest { return None; }
        let mut end = self.wrapped_until.unwrap_or(oldest).clamp(oldest,edge);
        while end < edge && term.grid()[Line(self.line_of(end))][term.last_column()].flags.contains(Flags::WRAPLINE) {
            end += 1;
        }
        self.wrapped_until = Some(end);
        if end == edge {
            if self.repeated {
                if let Some((line,col)) = self.history.align_run(oldest,edge,self.literal_overlap?+1) {
                    return Some(Point::new(Line(self.line_of(line)),Column(col)));
                }
            }
            self.history.clear();
            return Some(Point::new(term.topmost_line(),Column(0)));
        }
        let mut suffix = std::mem::take(&mut self.history);
        suffix.trim((end+1,0),(i64::MAX,usize::MAX));
        self.scan(term,Point::new(term.topmost_line(),Column(0)),self.line_of(end));
        suffix.prepend(std::mem::take(&mut self.history));
        self.history = suffix;
        None
    }

    fn repair_head<T>(&mut self, term: &Term<T>, oldest: i64, edge: i64) {
        if self.command.is_some() || self.literal_overlap.is_some() || self.indexed_top.is_none() || self.head == Some(oldest) || oldest >= edge { return; }
        let top = term.topmost_line().0;
        let limit = (self.line_of(edge)-1).min(top+HEAD_ROWS-1);
        let wrapped = |line: i32| term.grid()[Line(line)][term.last_column()].flags.contains(Flags::WRAPLINE);
        let last = (top..limit).find(|&line| !wrapped(line)).unwrap_or(limit);
        let end = Point::new(Line(last),term.last_column());
        let open = wrapped(last);
        let mut fresh = History::default();
        let mut resume = (oldest+i64::from(last-top)+1,0);
        let mut joined = false;
        for found in crate::search_matches::Matches::new(Point::new(Line(top),Column(0)),end,Direction::Right,term,&mut self.regex) {
            let point = |p: &Point| (i64::from(p.line.0)+self.scrolled,p.column.0);
            let span = Span { start: point(found.start()), end: point(found.end()) };
            if fresh.len() == 0 && span.start != (oldest,0) || open && *found.end() >= end { return; }
            let known = Group::History(&self.history);
            if known.get(known.partition_point(|s| s.start < span.start)) == Some(span) {
                resume = span.start;
                joined = true;
                break;
            }
            fresh.push(span,term.columns());
        }
        if fresh.len() == 0 || open && !joined { return; }
        self.history.trim(resume,(i64::MAX,usize::MAX));
        self.history.prepend(fresh);
    }

    pub(crate) fn over_budget<T>(&self, term: &Term<T>) -> bool {
        if self.building || !self.dirty { return false; }
        let Some(indexed) = self.indexed_top else { return true };
        let limit = (32_768/term.columns()).min(256) as i32;
        let oldest = self.scrolled + i64::from(term.topmost_line().0);
        let mut first = self.line_of(indexed.max(oldest));
        let minimum = term.bottommost_line().0+1-limit;
        if first < minimum { return true; }
        let group = Group::History(&self.history);
        let dropped = group.partition_point(|s| s.start.0 < oldest);
        if dropped != 0 && group.get(dropped-1).is_some_and(|s| s.end.0 >= oldest) { return true; }
        if self.literal_overlap.is_some_and(|n| n > 8192) { return true; }
        if let Some(start) = self.literal_start(term,first) { return start.line.0 < minimum; }
        while first > term.topmost_line().0 && term.grid()[Line(first-1)][term.last_column()].flags.contains(Flags::WRAPLINE) {
            if first <= minimum { return true; }
            first -= 1;
        }
        false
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
        let repaired = self.repair_prefix(term,topmost,from);
        if repaired.is_none() { self.repair_head(term,topmost,from); }
        self.head = Some(topmost);
        let start = repaired.or_else(|| self.literal_start(term,first)).unwrap_or_else(|| {
            while first > oldest_line && term.grid()[Line(first - 1)][term.last_column()].flags.contains(Flags::WRAPLINE) {
                first -= 1;
            }
            Point::new(Line(first), Column(0))
        });
        let boundary = screen_top + i64::from(first);
        self.history.trim((topmost,0),(boundary-1,usize::MAX));
        self.scan(term, start, term.bottommost_line().0);
        self.indexed_top = Some(screen_top);
        if let Some(c) = self.current {
            if self.position(c).is_none() {
                self.current = None;
            }
        }
    }

    pub(crate) fn add_chunk(&mut self, history: History, spans: Vec<Span>, end: i64, preview: bool) {
        if preview {
            if self.preview.is_empty() { self.preview = spans; } else { self.preview.extend(spans); }
        } else {
            self.history.append(history);
            if self.screen.is_empty() { self.screen = spans; } else { self.screen.extend(spans); }
            if self.preview.first().is_some_and(|span| preview_complete(span,end)) {
                let expired = self.preview.partition_point(|span| preview_complete(span,end));
                self.preview.drain(..expired);
            }
        }
    }

    pub(crate) fn finish_build(&mut self, indexed_top: i64) {
        self.preview.clear();
        self.indexed_top = Some(indexed_top);
        self.head = None;
        self.building = false;
        if self.current.is_some_and(|c| self.position(c).is_none()) { self.current = None; }
    }

    fn groups(&self) -> [Group<'_>; 3] {
        [Group::History(&self.history), Group::Slice(&self.screen), Group::Slice(&self.preview)]
    }

    fn position(&self, current: Span) -> Option<usize> {
        let mut offset = 0;
        for group in self.groups() {
            let index = group.partition_point(|s| s < current);
            if group.get(index) == Some(current) { return Some(offset + index); }
            offset += group.len();
        }
        None
    }

    fn all(&self) -> impl DoubleEndedIterator<Item = Span> + '_ {
        self.groups().into_iter().flat_map(|group| group.iter_from(0))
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
                at.checked_sub(1).and_then(|i| group.get(i))
            }).or_else(newest),
            (Some(c), false) => self.groups().into_iter().find_map(|group| {
                group.get(group.partition_point(|s| s.start <= c.start))
            }).or_else(|| self.all().next()),
        }?;
        self.current = Some(next);
        Some(Point::new(Line(self.line_of(next.start.0)), Column(next.start.1)))
    }

    pub fn visible(&self, display_offset: usize, rows: usize, cols: usize) -> Vec<VisibleMatch> {
        let mut out = Vec::new();
        self.visible_into(display_offset,rows,cols,&mut out);
        out
    }

    pub(crate) fn visible_into(&self, display_offset: usize, rows: usize, cols: usize, out: &mut Vec<VisibleMatch>) {
        out.clear();
        let top = self.scrolled - display_offset as i64;
        let bottom = top + rows as i64 - 1;
        for s in self.groups().into_iter().flat_map(|group| {
            let first = group.partition_point(|s| s.end.0 < top);
            group.iter_from(first).take_while(|s| s.start.0 <= bottom)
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
    }

    pub(crate) fn overview(&mut self, history: usize, offset: usize, screen_rows: usize) -> SearchOverview {
        let SearchRuler { index, current_row, total_lines, viewport_start, viewport_rows } = self.ruler(history,offset,screen_rows);
        SearchOverview { rows: index.rows.to_vec(), current_row, total_lines, viewport_start, viewport_rows }
    }

    pub(crate) fn ruler(&mut self, history: usize, offset: usize, screen_rows: usize) -> SearchRuler {
        let first = self.scrolled - history as i64;
        let total_lines = history + screen_rows;
        let current_row = self.current.and_then(|span| usize::try_from(span.start.0 - first).ok()).filter(|&row| row < total_lines);
        let index = if let Some(index) = &self.overview_rows { index.clone() } else {
            let index = Ruler::new(self.collect_rows(first,total_lines));
            if !self.building { self.overview_rows = Some(index.clone()); }
            index
        };
        SearchRuler { index, current_row, total_lines, viewport_start: history.saturating_sub(offset), viewport_rows: screen_rows }
    }

    fn collect_rows(&self, first: i64, total_lines: usize) -> Vec<usize> {
        let mut rows = Vec::with_capacity((self.history.len() + self.screen.len()).min(OVERVIEW_LIMIT));
        let mut next = 0;
        for group in self.groups() {
            let at = |i| {
                #[cfg(test)]
                ROW_PROBES.set(ROW_PROBES.get()+1);
                group.get(i)
            };
            let mut step = 1;
            let mut i = 0;
            while let Some(span) = at(i) {
                let start = (span.start.0-first).max(0) as usize;
                let end = (span.end.0-first+1).max(0) as usize;
                rows.extend((start.max(next)..end.min(total_lines)).take(OVERVIEW_LIMIT-rows.len()));
                if rows.len() == OVERVIEW_LIMIT { return rows; }
                next = end.max(next);
                let covered = |j| at(j).is_some_and(|s| s.end.0 <= span.end.0);
                let mut lo = i+1;
                let mut hi = (i+step).min(group.len());
                if !covered(hi) {
                    if hi == lo || covered(hi-1) { i = hi; continue; }
                } else {
                    loop {
                        lo = hi+1;
                        hi = (hi+(hi-i)).min(group.len());
                        if !covered(hi) { break; }
                    }
                }
                while lo < hi {
                    let mid = lo+(hi-lo)/2;
                    if covered(mid) { lo = mid+1; } else { hi = mid; }
                }
                step = lo-i;
                i = lo;
            }
        }
        rows
    }

    pub(crate) fn select_nearest(&mut self, row: usize, history: usize) -> bool {
        let absolute = self.scrolled - history as i64 + row as i64;
        self.current = self.groups().into_iter().flat_map(|spans| {
            let at = spans.partition_point(|span| span.start.0 < absolute);
            [at.checked_sub(1).and_then(|prev| spans.get(prev)), spans.get(at)].into_iter().flatten()
        }).min_by_key(|span| {
            let distance = if absolute < span.start.0 { span.start.0 - absolute } else { (absolute - span.end.0).max(0) };
            (distance, span.start)
        });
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
