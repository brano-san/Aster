use crate::command_marks::Marks;
use crate::{Column, Flags, Line, Listener, Terminal, TermMode};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::LineLength;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::SystemTime;

const LIMIT: usize = 1000;
const LINE_LIMIT: usize = 64 * 1024;

pub struct Hit {
    pub rule: Arc<str>,
    pub start: usize,
    pub collect: bool,
    pub notify: bool,
}

pub type Matcher = Arc<dyn Fn(&str) -> Vec<Hit> + Send + Sync>;

#[derive(Clone)]
pub struct MatchedLine {
    pub id: u64,
    pub text: Arc<str>,
    pub time: SystemTime,
    alt: Option<(u64, i32)>,
}

struct Prefix {
    first: i32,
    resume: i32,
    bytes: usize,
}

#[derive(Default)]
pub(crate) struct Monitor {
    matcher: Option<Matcher>,
    entries: VecDeque<MatchedLine>,
    pending: BTreeMap<Arc<str>, Arc<str>>,
    last: BTreeMap<(Arc<str>, usize), u64>,
    next: u64,
    screen: u64,
    pub dirty: bool,
    pub deferred: bool,
    pub coalesce: bool,
    scratch: String,
    prefix: Option<Prefix>,
}

pub(crate) fn logical_line(term: &Term<Listener>, at: i32) -> (i32, String) {
    let mut text = String::new();
    let first = collect_line(term,at,&mut text,&mut None);
    (first,text)
}

#[cfg(test)]
std::thread_local!(static COLLECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

#[cfg(test)]
std::thread_local!(static VISITED_CELLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

fn collect_line(term: &Term<Listener>, at: i32, text: &mut String, prefix: &mut Option<Prefix>) -> i32 {
    #[cfg(test)]
    COLLECTIONS.set(COLLECTIONS.get()+1);
    let grid = term.grid();
    let last = term.last_column();
    let oldest = term.topmost_line().0;
    let limit = LINE_LIMIT / term.columns();
    let (first,mut row) = if let Some(p) = prefix.take().filter(|p| p.first >= oldest && p.resume < at) {
        text.truncate(p.bytes);
        if (at-p.first) as usize > limit { text.clear(); return at; }
        (p.first,p.resume)
    } else {
        text.clear();
        let mut row = at;
        while row > oldest && grid[Line(row-1)][last].flags.contains(Flags::WRAPLINE) {
            row -= 1;
            if (at-row) as usize > limit { return at; }
        }
        (row,row)
    };
    let mut next = None;
    loop {
        if row == at-1 && row > first {
            next = Some(Prefix { first,resume:row,bytes:text.len() });
        }
        let line = &grid[Line(row)];
        let cols = 0..line.line_length().0;
        #[cfg(test)]
        VISITED_CELLS.set(VISITED_CELLS.get()+cols.len());
        for col in cols {
            if text.len() >= LINE_LIMIT { text.clear(); return first; }
            let cell = &line[Column(col)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) { continue; }
            if crate::protected_output::masked(cell, text) { continue; }
            text.push(cell.c);
            if let Some(extra) = cell.zerowidth() { text.extend(extra); }
        }
        if text.len() > LINE_LIMIT || (row - first) as usize > limit { text.clear(); return first; }
        if row == term.bottommost_line().0 || !line[last].flags.contains(Flags::WRAPLINE) { break; }
        row += 1;
    }
    *prefix = next;
    first
}

pub(crate) fn announce(queue: &mut VecDeque<char>, line: &str) {
    let text = line.trim_end();
    if text.is_empty() || queue.len() >= 500 { return; }
    if !queue.is_empty() { queue.push_back('\n'); }
    queue.extend(text.chars().take(500-queue.len()));
}

impl Monitor {
    pub(crate) fn invalidate(&mut self) { self.prefix = None; }

    pub(crate) fn shifted(&mut self, from: i32, delta: i32) {
        if from == 0 && delta < 0 {
            if let Some(p) = &mut self.prefix {
                p.first += delta;
                p.resume += delta;
            }
        } else { self.invalidate(); }
    }

    pub(crate) fn screen_changed(&mut self) {
        self.invalidate();
        self.screen = self.screen.wrapping_add(1);
        self.last.clear();
        self.dirty = false;
        self.deferred = false;
    }

    pub(crate) fn observe(&mut self, term: &Term<Listener>, marks: &mut Marks, protected: Option<&crate::protected_output::ProtectedOutput>, end: bool, queue: Option<&mut VecDeque<char>>) {
        let matcher = self.matcher.as_ref().filter(|_| self.dirty);
        if matcher.is_some() || queue.is_some() {
            let row = collect_line(term,term.grid().cursor.point.line.0,&mut self.scratch,&mut self.prefix);
            let line = self.scratch.as_str();
            let line = protected.map_or(std::borrow::Cow::Borrowed(line),|p| p.clean_line(line));
            if let Some(queue) = queue { announce(queue,&line); }
            let hits = matcher.filter(|_| !line.is_empty()).map_or_else(Vec::new,|f| f(&line));
            let mut shared: Option<Arc<str>> = None;
            let mut text = || shared.get_or_insert_with(|| Arc::from(line.as_ref())).clone();
            let mut active = BTreeMap::new();
            for hit in hits.into_iter().take(LIMIT) {
                let key = (hit.rule.clone(), hit.start);
                let id = if let Some(id) = self.last.remove(&key) {
                    if let Some(first) = self.entries.front().filter(|_| hit.collect) {
                        let base = first.id;
                        if let Ok(index) = self.entries.binary_search_by_key(&id.wrapping_sub(base), |e| e.id.wrapping_sub(base)) {
                            self.entries[index].text = text();
                        }
                    }
                    id
                } else {
                    self.next = self.next.wrapping_add(1);
                    if hit.notify { self.pending.insert(hit.rule, text()); }
                    if hit.collect {
                        if self.entries.len() == LIMIT {
                            let oldest = self.entries.pop_front().unwrap().id;
                            marks.remove_match(oldest);
                        }
                        let alt = term.mode().contains(TermMode::ALT_SCREEN).then_some((self.screen, row));
                        if alt.is_none() { marks.anchor_match(self.next, row); }
                        self.entries.push_back(MatchedLine { id: self.next, text: text(), time: SystemTime::now(), alt });
                    }
                    self.next
                };
                active.insert(key, id);
            }
            self.last = active;
        }
        self.dirty = false;
        self.deferred = false;
        if end { self.last.clear(); self.invalidate(); }
    }
}

impl Terminal {
    pub fn watch_lines(&mut self, matcher: Option<Matcher>) {
        if self.matched_lines.is_none() && matcher.is_none() { return; }
        let monitor = self.matched_lines.get_or_insert_with(Default::default);
        monitor.coalesce = false;
        monitor.matcher = matcher;
        monitor.last.clear();
        monitor.pending.clear();
    }

    pub fn watch_appended_lines(&mut self, matcher: Matcher) {
        self.watch_lines(Some(matcher));
        self.matched_lines.as_mut().unwrap().coalesce = true;
    }

    pub fn collected_lines(&self) -> impl DoubleEndedIterator<Item = &MatchedLine> {
        self.matched_lines.iter().flat_map(|m| m.entries.iter())
    }

    pub fn take_match_notifications(&mut self) -> BTreeMap<Arc<str>, Arc<str>> {
        self.matched_lines.as_mut().map_or_else(BTreeMap::new, |m| std::mem::take(&mut m.pending))
    }

    pub fn reveal_collected_line(&mut self, id: u64) -> bool {
        let Some(monitor) = &self.matched_lines else { return false };
        let Some(entry) = monitor.entries.iter().find(|e| e.id == id) else { return false };
        let alt = self.mode().contains(TermMode::ALT_SCREEN);
        let row = match entry.alt {
            Some((screen, row)) if alt && screen == monitor.screen => row,
            None if !alt => match self.marks.match_row(id) { Some(row) => row, None => return false },
            _ => return false,
        };
        let (top, bottom) = self.buffer_lines();
        if !(top..=bottom).contains(&row) { return false; }
        let (_, text) = logical_line(&self.term, row);
        let text = self.protected_output.as_ref().map_or_else(|| text.clone(), |filter| filter.clean_text(&text));
        if text != entry.text.as_ref() { return false; }
        self.reveal_line(row);
        true
    }
}

#[cfg(test)]
#[path = "../test/matched_lines.rs"]
mod tests;
