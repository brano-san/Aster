use crate::search::{compile, Search, SearchOptions, Span};
use crate::{Cell, Column, FairMutex, Flags, Line, Listener, Point, Size, Terminal};
use alacritty_terminal::grid::{Dimensions, Row};
use alacritty_terminal::index::Direction;
use alacritty_terminal::term::search::{RegexIter, RegexSearch};
use alacritty_terminal::term::Term;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update { Visible, Progress, Complete, Invalid, Changed }

pub type LineMatcher<'a> = dyn Fn(&str, &mut dyn FnMut(std::ops::Range<usize>)) + 'a;

pub(crate) struct Candidates {
    query: String,
    options: SearchOptions,
    rows: Vec<i64>,
}

#[derive(PartialEq)]
struct Version(Option<u64>, Size);

impl Version {
    fn of(term: &Terminal) -> Self { Self(term.search.as_ref().map(|s| s.generation), term.size()) }
}

#[cfg(test)]
std::thread_local!(static COPIED_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

struct Scanner<'a> {
    terminal: &'a FairMutex<Terminal>,
    cancelled: &'a AtomicBool,
    listener: Listener,
    version: Version,
    indexed_top: i64,
    regex: RegexSearch,
    scope: Option<(Point, Point)>,
}

impl Scanner<'_> {
    fn stopped(&self) -> bool { self.cancelled.load(Ordering::Acquire) }

    fn scan_lines(&self, range: std::ops::RangeInclusive<i64>, query: &str, options: SearchOptions, matcher: &LineMatcher) -> Option<i64> {
        let cols = self.version.1.cols;
        let chunk = (8192 / cols).clamp(1, 128);
        let end = *range.end();
        let (seq, previous) = {
            let mut term = self.terminal.lock();
            if self.stopped() || Version::of(&term) != self.version { return None; }
            (term.output_seq(), term.search_candidates.take())
        };
        let candidates = previous.filter(|c| c.options == options && query.starts_with(&c.query));
        let refined = candidates.is_some();
        let mut lines: Box<dyn Iterator<Item = i64>> = match candidates {
            Some(c) => Box::new(c.rows.into_iter()),
            _ => Box::new(range),
        };
        let mut history = crate::search_history::History::default();
        let mut screen = Vec::new();
        let mut resume = end + 1;
        let mut rows = Vec::new();
        let mut bytes = Vec::with_capacity(chunk * cols);
        let mut batch = Vec::with_capacity(chunk);
        let overlap = crate::search_literal::overlap(query,options);
        let mut tail = crate::search_literal::Tail::default();
        let mut wraps = [false;128];
        let mut wrapped = false;
        'batches: loop {
            batch.clear();
            batch.extend(lines.by_ref().take(chunk));
            if batch.is_empty() { break; }
            bytes.clear();
            {
                let term = self.terminal.lock();
                if self.stopped() || Version::of(&term) != self.version || term.output_seq() != seq { return None; }
                for (i,&line) in batch.iter().enumerate() {
                    if line < -(term.history() as i64) { return None; }
                    let row = &term.term.grid()[Line(line as i32)];
                    wraps[i] = row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
                    if wraps[i] && (overlap.is_none() || refined) {
                        resume = batch[0];
                        break 'batches;
                    }
                    for col in 0..cols {
                        let c = row[Column(col)].c;
                        if !c.is_ascii() {
                            resume = tail.start.unwrap_or(batch[0]);
                            break 'batches;
                        }
                        bytes.push(c as u8);
                    }
                }
            }
            for (i,(&line, text)) in batch.iter().zip(bytes.chunks_exact(cols)).enumerate() {
                let text = std::str::from_utf8(text).unwrap();
                let mut found = false;
                let mut add = |span: Span| {
                    found = true;
                    if span.end.0 < 0 { history.push(span,cols); } else { screen.push(span); }
                };
                if wraps[i] || tail.start.is_some() {
                    wrapped = true;
                    tail.row(line,text,wraps[i],overlap.unwrap(),matcher,add);
                } else {
                    matcher(text,&mut |m| {
                        if !m.is_empty() && m.end <= cols {
                            add(Span { start: (line,m.start), end: (line,m.end - 1) });
                        }
                    });
                }
                if found && !wrapped && !options.regex && !options.whole_word { rows.push(line); }
            }
        }
        if resume <= end && tail.start.is_some() {
            history.trim((i64::MIN,0),(resume-1,usize::MAX));
            screen.retain(|span| span.end.0 < resume);
        }
        let mut term = self.terminal.lock();
        if self.stopped() || Version::of(&term) != self.version || term.output_seq() != seq { return None; }
        if refined && resume <= end { return None; }
        let search = term.search.as_mut().filter(|s| s.building)?;
        search.history = history;
        search.screen = screen;
        search.preview.retain(|span| span.end.0 >= resume);
        if resume > end && !wrapped && !options.regex && !options.whole_word {
            term.search_candidates = Some(Candidates { query: query.to_owned(), options, rows });
        }
        Some(resume)
    }

    fn scan(&mut self, start: i64, end: i64, preview: bool, update: &mut impl FnMut(Update)) -> bool {
        let cols = self.version.1.cols;
        let chunk = (8192 / cols).clamp(1, 128) as i64;
        let mut pending = Vec::new();
        let mut base = start;
        let mut line = start;
        let mut last_update = Instant::now();
        let mut scratch = None;
        while line <= end && !self.stopped() {
            let last;
            let previous;
            {
                let terminal = self.terminal.lock();
                if Version::of(&terminal) != self.version { return false; }
                let top = terminal.search.as_ref().unwrap().scrolled;
                let oldest = top - terminal.history() as i64;
                if base < oldest {
                    let lost = (oldest - base).min(pending.len() as i64) as usize;
                    pending.drain(..lost);
                    base = oldest;
                    line = line.max(oldest);
                }
                if line > end { break; }
                last = (line + chunk - 1).min(end);
                previous = pending.len();
                #[cfg(test)]
                COPIED_ROWS.with(|count| count.set(count.get() + (last-line+1) as usize));
                pending.extend((line..=last).map(|i| terminal.term.grid()[Line((i - top) as i32)].clone()));
            }
            line = last + 1;
            let complete = if last == end { pending.len() } else {
                pending[previous..].iter().rposition(|r: &Row<Cell>| !r[Column(cols - 1)].flags.contains(Flags::WRAPLINE)).map_or(0, |i| previous + i + 1)
            };
            if complete == 0 { continue; }
            let tail = pending.split_off(complete);
            if scratch.as_ref().is_none_or(|copy: &Term<Listener>| copy.screen_lines() != complete) {
                scratch = Some(Term::new(Default::default(), &Size::new(cols, complete), self.listener.clone()));
            }
            let copy = scratch.as_mut().unwrap();
            for (i, row) in pending.drain(..).enumerate() { copy.grid_mut()[Line(i as i32)] = row; }
            pending = tail;
            let from = Point::new(Line(0), Column(0));
            let to = Point::new(Line(complete as i32 - 1), Column(cols - 1));
            let mut spans = Vec::new();
            for found in RegexIter::new(from, to, Direction::Right, copy, &mut self.regex) {
                if self.cancelled.load(Ordering::Relaxed) { return false; }
                let absolute = |p: &Point| (base + i64::from(p.line.0), p.column.0);
                let span = Span { start: absolute(found.start()), end: absolute(found.end()) };
                if self.scope.is_none_or(|(a, b)| span.start >= (i64::from(a.line.0), a.column.0) && span.end <= (i64::from(b.line.0), b.column.0)) { spans.push(span); }
            }
            base += complete as i64;
            {
                let mut terminal = self.terminal.lock();
                if self.stopped() || Version::of(&terminal) != self.version { return false; }
                let history = terminal.history() as i64;
                let Some(search) = terminal.search.as_mut().filter(|s| s.building) else { return false };
                spans.retain(|span| span.start.0 >= search.scrolled - history);
                search.add_chunk(spans, base - 1, preview, self.indexed_top,cols);
                terminal.bump();
            }
            if !preview && last_update.elapsed() >= Duration::from_millis(32) {
                update(Update::Progress);
                last_update = Instant::now();
            }
        }
        !self.stopped()
    }
}

pub fn run(terminal: &FairMutex<Terminal>, query: &str, options: SearchOptions, cancelled: &AtomicBool, update: impl FnMut(Update)) {
    run_scoped(terminal, query, options, cancelled, None, update);
}

pub fn run_scoped(terminal: &FairMutex<Terminal>, query: &str, options: SearchOptions, cancelled: &AtomicBool, command: Option<u64>, update: impl FnMut(Update)) {
    run_with_lines(terminal, query, options, cancelled, command, None, update);
}

pub fn run_with_lines(terminal: &FairMutex<Terminal>, query: &str, options: SearchOptions, cancelled: &AtomicBool, command: Option<u64>, matcher: Option<&LineMatcher>, mut update: impl FnMut(Update)) {
    if cancelled.load(Ordering::Acquire) { return; }
    let Ok(regex) = compile(query, options) else { update(Update::Invalid); return };
    let (version, offset, history, listener, scope) = {
        let mut term = terminal.lock();
        if cancelled.load(Ordering::Acquire) { return; }
        let mut search = Search::for_query(regex.clone(),query,options);
        search.command = command;
        let scope = command.and_then(|id| term.search_command_bounds(id));
        search.set_scope(scope);
        search.building = true;
        search.dirty = false;
        term.search = Some(search);
        (Version::of(&term), term.display_offset() as i64, term.history(), term.listener.clone(), scope)
    };
    let bottom = version.1.rows as i64 - 1;
    let oldest = -(history as i64);
    let (from, to) = scope.map_or(if command.is_some() { (0, -1) } else { (oldest, bottom) }, |(a, b)| (i64::from(a.line.0), i64::from(b.line.0)));
    let mut scan = Scanner { terminal, cancelled, listener, version, regex, scope, indexed_top: 0 };
    if scan.scan(from.max(-offset), to.min(bottom - offset), true, &mut update) {
        {
            let mut term = terminal.lock();
            if cancelled.load(Ordering::Acquire) { return; }
            if Version::of(&term) == scan.version { term.search_step(true); }
        }
        update(Update::Visible);
        let end = {
            let term = terminal.lock();
            scan.indexed_top = term.search.as_ref().map_or(0, |search| search.scrolled);
            if command.is_none() { scan.indexed_top + bottom } else { to }
        };
        let resume = matcher.filter(|_| command.is_none() && scan.indexed_top == 0)
            .and_then(|m| scan.scan_lines(from..=end, query, options, m)).unwrap_or(from);
        if resume > end || scan.scan(resume, end, false, &mut update) {
            let mut term = terminal.lock();
            if cancelled.load(Ordering::Acquire) { return; }
            if Version::of(&term) == scan.version {
                if let Some(search) = &mut term.search {
                    search.finish_build(scan.indexed_top);
                    if search.current_point().is_none() { term.search_step(true); }
                }
                term.bump();
                drop(term);
                update(Update::Complete);
                return;
            }
        }
    }
    if !cancelled.load(Ordering::Acquire) { update(Update::Changed); }
}

#[cfg(test)]
#[path = "../test/search_index.rs"]
mod tests;
