use crate::search::{compile, Search, SearchOptions, Span};
use crate::{Cell, Column, FairMutex, Flags, Line, Listener, Point, Size, Terminal};
use alacritty_terminal::grid::{Dimensions, Row};
use alacritty_terminal::index::Direction;
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::Term;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update { Visible, Progress, Complete, Invalid, Changed }

pub type LineMatcher<'a> = dyn Fn(&str, &mut dyn FnMut(std::ops::Range<usize>)) + 'a;

pub type CancellableMatcher<'a> = dyn Fn(&str, &mut dyn FnMut(std::ops::Range<usize>) -> std::ops::ControlFlow<()>) + 'a;

pub struct LineSearch<'a> {
    pub matcher: &'a CancellableMatcher<'a>,
    pub matches_empty: bool,
}

pub(crate) struct Candidates {
    query: String,
    options: SearchOptions,
    prefix: std::ops::Range<i64>,
    rows: Vec<[i32;2]>,
}

#[derive(PartialEq)]
struct Version(Option<u64>, Size);

impl Version {
    fn of(term: &Terminal) -> Self { Self(term.search.as_ref().map(|s| s.generation), term.size()) }
}

#[cfg(test)]
std::thread_local!(static COPIED_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

#[cfg(test)]
std::thread_local!(static AFTER_ORIGIN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) });

#[cfg(test)]
std::thread_local!(static UNDER_LOCK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

#[cfg(test)]
std::thread_local!(static PEAK_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

fn overlap_rows(query: &str, options: SearchOptions, cols: usize) -> Option<usize> {
    if options.whole_word || options.regex && query.contains(['*','+','{','^','$','\\']) { return None; }
    Some((3 * query.chars().count()+2).div_ceil(cols))
}

struct Scanner<'a> {
    overlap: Option<usize>,
    repeat_width: usize,
    matcher: Option<&'a LineMatcher<'a>>,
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

    fn scan_lines(&mut self, query: &str, options: SearchOptions, matcher: &LineMatcher, live: bool) -> Option<(i64,i64)> {
        let cols = self.version.1.cols;
        let chunk = (8192 / cols).clamp(1, 128);
        let (seq,first,previous) = {
            let mut term = self.terminal.lock();
            if self.stopped() || Version::of(&term) != self.version { return None; }
            self.indexed_top = term.search.as_ref()?.scrolled;
            (term.output_seq(),self.indexed_top - term.history() as i64,term.search_candidates.take())
        };
        #[cfg(test)]
        if let Some(hook) = AFTER_ORIGIN.take() { hook(); }
        let end = self.indexed_top + self.version.1.rows as i64 - 1;
        let candidates = previous.filter(|c| !live && self.indexed_top == 0 && c.options == options && query.starts_with(&c.query));
        let refined = candidates.is_some();
        let mut lines = candidates.map(|c| c.prefix.chain(c.rows.into_iter().flat_map(|[a,b]| i64::from(a)..=i64::from(b))));
        let mut cursor = first;
        let mut history = crate::search_history::History::default();
        let mut screen = Vec::new();
        let mut resume = end + 1;
        let mut prefix = (first-self.indexed_top)..(first-self.indexed_top);
        let mut rows: Vec<[i32;2]> = Vec::new();
        let mut bytes = vec![0;chunk * cols];
        let mut batch = Vec::with_capacity(chunk);
        let overlap = crate::search_literal::overlap(query,options);
        let mut tail = crate::search_literal::Tail::default();
        let mut wraps = [false;128];
        let mut wrapped = false;
        let mut unicode = Vec::new();
        let mut symbols = Vec::new();
        let mut mapped = crate::search_wrapped::Wrapped::default();
        let mut candidate = |line:i64| {
            let row = line-self.indexed_top;
            if prefix.is_empty() || row == prefix.end {
                if prefix.is_empty() { prefix.start = row; }
                prefix.end = row+1;
            } else if let Some([_,last]) = rows.last_mut().filter(|r| i64::from(r[1])+1 == row) {
                *last = row as i32;
            } else {
                rows.push([row as i32;2]);
            }
        };
        let collect = !options.regex && !options.whole_word;
        'batches: loop {
            batch.clear();
            if let Some(lines) = lines.as_mut() {
                batch.extend(lines.by_ref().take(chunk));
            } else {
                let stop = (cursor+chunk as i64).min(end+1);
                batch.extend(cursor..stop);
                cursor = stop;
            }
            if batch.is_empty() { break; }
            symbols.clear();
            let mut plain = tail.start.is_none();
            {
                let term = self.terminal.lock();
                if self.stopped() || Version::of(&term) != self.version || (!live && term.output_seq() != seq) { return None; }
                let top = term.search.as_ref()?.scrolled;
                let oldest = top - term.history() as i64;
                let lost = batch.partition_point(|&line| line < oldest);
                if lost != 0 {
                    tail = Default::default();
                    batch.drain(..lost);
                }
                for (i,&line) in batch.iter().enumerate() {
                    let row = &term.term.grid()[Line((line-top) as i32)];
                    wraps[i] = row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
                    if wraps[i] && (overlap.is_none() || refined) {
                        resume = batch[0];
                        break 'batches;
                    }
                    plain &= !wraps[i];
                    let mut bits = 0;
                    let dest = &mut bytes[i*cols..(i+1)*cols];
                    for (dst,cell) in dest.iter_mut().zip(&row[..Column(cols)]) {
                        bits |= cell.c as u32;
                        *dst = cell.c as u8;
                    }
                    if bits > 127 {
                        if overlap.is_none() || wraps[i] || i == 0 && tail.start.is_some() || i != 0 && wraps[i-1] {
                            resume = tail.start.unwrap_or(batch[0]);
                            break 'batches;
                        }
                        #[cfg(test)]
                        COPIED_ROWS.set(COPIED_ROWS.get()+1);
                        unicode.push(i);
                        symbols.extend(row[..Column(cols)].iter().map(|cell| (cell.c,cell.flags)));
                    }
                }
            }
            if plain && unicode.is_empty() {
                let text = std::str::from_utf8(&bytes[..batch.len()*cols]).unwrap();
                for (i,&line) in batch.iter().enumerate() {
                    let mut found = false;
                    matcher(&text[i*cols..(i+1)*cols],&mut |m| {
                        if !m.is_empty() && m.end <= cols {
                            found = true;
                            let span = Span { start:(line,m.start),end:(line,m.end-1) };
                            if line < self.indexed_top { history.push(span,cols); } else { screen.push(span); }
                        }
                    });
                    if found && collect && !wrapped { candidate(line); }
                }
                continue;
            }
            let mut other = unicode.drain(..).zip(symbols.chunks_exact(cols)).peekable();
            for (i,(&line, text)) in batch.iter().zip(bytes.chunks_exact(cols)).enumerate() {
                let mut found = false;
                let mut add = |span: Span| {
                    found = true;
                    if span.end.0 < self.indexed_top { history.push(span,cols); } else { screen.push(span); }
                };
                if let Some((_,row)) = other.next_if(|(at,_)| *at == i) {
                    mapped.isolated(line,row);
                    mapped.matches(cols,matcher,self.cancelled,add);
                } else if wraps[i] || tail.start.is_some() {
                    let text = std::str::from_utf8(text).unwrap();
                    wrapped = true;
                    tail.row(line,text,wraps[i] && line < end,overlap.unwrap(),matcher,add);
                } else {
                    matcher(std::str::from_utf8(text).unwrap(),&mut |m| {
                        if !m.is_empty() && m.end <= cols {
                            add(Span { start: (line,m.start), end: (line,m.end - 1) });
                        }
                    });
                }
                if found && !wrapped && collect { candidate(line); }
            }
        }
        if resume <= end && tail.start.is_some() {
            history.trim((i64::MIN,0),(resume-1,usize::MAX));
            screen.retain(|span| span.end.0 < resume);
        }
        let mut term = self.terminal.lock();
        if self.stopped() || Version::of(&term) != self.version || (!live && term.output_seq() != seq) { return None; }
        if refined && resume <= end { return None; }
        let changed = term.output_seq() != seq || term.search.as_ref()?.scrolled != self.indexed_top;
        if changed && !live { return None; }
        let search = term.search.as_mut().filter(|s| s.building)?;
        search.dirty |= changed;
        search.history = history;
        search.screen = screen;
        search.preview.retain(|span| span.end.0 >= resume);
        if !changed && resume > end && !wrapped && !options.regex && !options.whole_word {
            term.search_candidates = Some(Candidates { query: query.to_owned(), options, prefix, rows });
        }
        Some((resume,end))
    }

    fn publish(&self, mut packed: crate::search_history::History, mut spans: Vec<Span>, end: i64, preview: bool) -> bool {
        let mut terminal = self.terminal.lock();
        if self.stopped() || Version::of(&terminal) != self.version { return false; }
        #[cfg(test)]
        let before = crate::search_history::PUSHES.get();
        let history = terminal.history() as i64;
        let Some(search) = terminal.search.as_mut().filter(|s| s.building) else { return false };
        let oldest = search.scrolled-history;
        packed.trim((oldest,0),(i64::MAX,usize::MAX));
        let expired = spans.partition_point(|span| span.start.0 < oldest);
        spans.drain(..expired);
        search.add_chunk(packed,spans,end,preview);
        #[cfg(test)]
        UNDER_LOCK.set(UNDER_LOCK.get()+crate::search_history::PUSHES.get()-before);
        terminal.bump();
        true
    }

    fn scan(&mut self, start: i64, end: i64, preview: bool, update: &mut impl FnMut(Update)) -> bool {
        let cols = self.version.1.cols;
        let chunk = (8192 / cols).clamp(1, 128) as i64;
        let mut pending = Vec::new();
        let mut base = start;
        let mut resume = (start,0);
        let mut wrapped = crate::search_wrapped::Wrapped::default();
        let mut carry: Option<Span> = None;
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
                if carry.is_some_and(|span| span.start.0 < oldest) || wrapped.first().is_some_and(|first| first < oldest) { return false; }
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
            #[cfg(test)]
            PEAK_ROWS.set(PEAK_ROWS.get().max(pending.len()));
            if let Some(matcher) = self.matcher.filter(|_| !preview && self.overlap.is_none() && (complete == 0 || wrapped.first().is_some())) {
                let mut spans = Vec::new();
                let mut packed = crate::search_history::History::default();
                for row in pending.drain(..) {
                    if self.stopped() { return false; }
                    wrapped.push(base,&row,self.scope);
                    if base == end || !row[Column(cols-1)].flags.contains(Flags::WRAPLINE) {
                        wrapped.finish(cols,matcher,self.cancelled,|span| {
                            if !self.stopped() {
                                if span.end.0 < self.indexed_top { packed.push(span,cols); }
                                else { spans.push(span); }
                            }
                        });
                    }
                    base += 1;
                }
                let through = wrapped.first().unwrap_or(base)-1;
                if !self.publish(packed,spans,through,false) { return false; }
                continue;
            }
            let split_repeat = !preview && self.repeat_width != 0 && complete == 0;
            let keep = if split_repeat {
                let overlap = (self.repeat_width-1).div_ceil(cols);
                if pending.len() <= overlap { continue; }
                overlap
            } else if complete == 0 {
                let Some(overlap) = self.overlap else { continue };
                if pending.len() <= overlap { continue; }
                overlap
            } else { 0 };
            let complete = if keep == 0 && !split_repeat { complete } else { pending.len() };
            let mut tail = pending.split_off(complete);
            if keep != 0 { tail.extend_from_slice(&pending[complete-keep..]); }
            let boundary = base + (complete-keep) as i64;
            if scratch.as_ref().is_none_or(|copy: &Term<Listener>| copy.screen_lines() != complete) {
                scratch = Some(Term::new(Default::default(), &Size::new(cols, complete), self.listener.clone()));
            }
            let copy = scratch.as_mut().unwrap();
            for (i, row) in pending.drain(..).enumerate() { copy.grid_mut()[Line(i as i32)] = row; }
            pending = tail;
            let mut from = if resume.0 < base { Point::new(Line(0),Column(0)) }
                else { Point::new(Line((resume.0-base) as i32),Column(resume.1)) };
            let mut to = Point::new(Line(complete as i32 - 1), Column(cols - 1));
            if let Some((a,b)) = self.scope {
                let local = |p: Point| Point::new(Line((i64::from(p.line.0)-base) as i32),p.column);
                from = from.max(local(a));
                to = to.min(local(b));
            }
            let mut spans = Vec::new();
            let mut packed = crate::search_history::History::default();
            let mut add = |span: Span| {
                if !preview && span.end.0 < self.indexed_top { packed.push(span,cols); }
                else { spans.push(span); }
            };
            let mut continued = None;
            let matches = (from <= to).then(|| crate::search_matches::Matches::new(from,to,Direction::Right,copy,&mut self.regex));
            for found in matches.into_iter().flatten() {
                if self.cancelled.load(Ordering::Relaxed) { return false; }
                let absolute = |p: &Point| (base + i64::from(p.line.0), p.column.0);
                let mut span = Span { start: absolute(found.start()), end: absolute(found.end()) };
                if span.start.0 >= boundary { break; }
                if *found.start() < from || *found.end() > to { continue; }
                if span.end.0 >= boundary {
                    resume = if span.end.1+1 == cols { (span.end.0+1,0) } else { (span.end.0,span.end.1+1) };
                }
                if let Some(previous) = carry.take() {
                    let next = if previous.end.1+1 == cols { (previous.end.0+1,0) } else { (previous.end.0,previous.end.1+1) };
                    if span.start == next { span.start = previous.start; }
                    else { add(previous); }
                }
                if split_repeat && span.end >= (boundary-1,cols-1) {
                    continued = Some(span);
                    break;
                }
                add(span);
            }
            if let Some(previous) = carry { add(previous); }
            carry = continued;
            base = boundary;
            let through = carry.map_or(base,|span| span.start.0)-1;
            if !self.publish(packed,spans,through,preview) { return false; }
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

pub fn run_with_lines(terminal: &FairMutex<Terminal>, query: &str, options: SearchOptions, cancelled: &AtomicBool, command: Option<u64>, matcher: Option<&LineMatcher>, update: impl FnMut(Update)) {
    run_index(terminal,query,options,cancelled,command,(matcher,true),update);
}

fn repeat_width(query: &str, options: SearchOptions) -> usize {
    if !options.regex || options.whole_word { return 0; }
    let Some(atom) = query.strip_suffix(['*','+']) else { return 0 };
    let literal = if let Some(group) = atom.strip_prefix("(?:").and_then(|s| s.strip_suffix(')')) {
        group
    } else if atom.len() == 1 { atom } else { return 0 };
    if literal.len() <= 64 && literal.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') { literal.len() } else { 0 }
}

pub fn supports_chunked_repeat(query: &str, options: SearchOptions) -> bool {
    repeat_width(query,options) != 0
}

pub fn run_standard_search(terminal: &FairMutex<Terminal>, query: &str, options: SearchOptions, cancelled: &AtomicBool, command: Option<u64>, search: LineSearch<'_>, update: impl FnMut(Update)) {
    if supports_chunked_repeat(query,options) {
        run_scoped(terminal,query,options,cancelled,command,update);
    } else {
        run_with_cancellable_lines(terminal,query,options,cancelled,command,search,update);
    }
}

pub fn run_with_cancellable_lines(terminal: &FairMutex<Terminal>, query: &str, options: SearchOptions, cancelled: &AtomicBool, command: Option<u64>, search: LineSearch<'_>, update: impl FnMut(Update)) {
    use std::ops::ControlFlow;
    let adapter = |line:&str,hit:&mut dyn FnMut(std::ops::Range<usize>)| {
        if cancelled.load(Ordering::Acquire) { return; }
        (search.matcher)(line,&mut |m| {
            if cancelled.load(Ordering::Acquire) { return ControlFlow::Break(()); }
            if !m.is_empty() { hit(m); }
            if cancelled.load(Ordering::Acquire) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        });
    };
    run_index(terminal,query,options,cancelled,command,(Some(&adapter),!search.matches_empty),update);
}

fn run_index(terminal: &FairMutex<Terminal>, query: &str, options: SearchOptions, cancelled: &AtomicBool, command: Option<u64>, (matcher,fast_lines): (Option<&LineMatcher>,bool), mut update: impl FnMut(Update)) {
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
    let overlap = overlap_rows(query,options,version.1.cols);
    let repeat_width = if matcher.is_none() { repeat_width(query,options) } else { 0 };
    let mut scan = Scanner { overlap,repeat_width,matcher,terminal, cancelled, listener, version, regex, scope, indexed_top: 0 };
    if scan.scan(from.max(-offset), to.min(bottom - offset), true, &mut update) {
        {
            let mut term = terminal.lock();
            if cancelled.load(Ordering::Acquire) { return; }
            if Version::of(&term) == scan.version { term.search_step(true); }
        }
        update(Update::Visible);
        let fast = matcher.filter(|_| fast_lines && command.is_none()).and_then(|m| {
            scan.scan_lines(query,options,m,false).or_else(|| scan.scan_lines(query,options,m,true))
        });
        let (resume,end) = fast.unwrap_or_else(|| {
            let term = terminal.lock();
            scan.indexed_top = term.search.as_ref().map_or(0, |search| search.scrolled);
            if command.is_none() { (scan.indexed_top - term.history() as i64,scan.indexed_top + bottom) } else { (from,to) }
        });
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
