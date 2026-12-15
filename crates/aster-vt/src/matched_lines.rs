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

#[derive(Default)]
pub(crate) struct Monitor {
    matcher: Option<Matcher>,
    entries: VecDeque<MatchedLine>,
    pending: BTreeMap<Arc<str>, Arc<str>>,
    last: BTreeMap<(Arc<str>, usize), u64>,
    next: u64,
    screen: u64,
    pub dirty: bool,
}

pub(crate) fn logical_line(term: &Term<Listener>, at: i32) -> (i32, String) {
    let grid = term.grid();
    let last = term.last_column();
    let mut row = at;
    while row > term.topmost_line().0 && grid[Line(row - 1)][last].flags.contains(Flags::WRAPLINE) {
        row -= 1;
        if (at - row) as usize > LINE_LIMIT / term.columns() { return (at, String::new()); }
    }
    let first = row;
    let mut text = String::new();
    loop {
        let line = &grid[Line(row)];
        for col in 0..line.line_length().0 {
            if text.len() >= LINE_LIMIT { return (first, String::new()); }
            let cell = &line[Column(col)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) { continue; }
            if crate::protected_output::masked(cell, &mut text) { continue; }
            text.push(cell.c);
            if let Some(extra) = cell.zerowidth() { text.extend(extra); }
        }
        if text.len() > LINE_LIMIT || (row - first) as usize > LINE_LIMIT / term.columns() { return (first, String::new()); }
        if row == term.bottommost_line().0 || !line[last].flags.contains(Flags::WRAPLINE) { break; }
        row += 1;
    }
    (first, text)
}

impl Monitor {
    pub(crate) fn screen_changed(&mut self) {
        self.screen = self.screen.wrapping_add(1);
        self.last.clear();
        self.dirty = false;
    }

    pub(crate) fn observe(&mut self, term: &Term<Listener>, marks: &mut Marks, protected: Option<&crate::protected_output::ProtectedOutput>, end: bool) {
        if let Some(matcher) = self.matcher.as_ref().filter(|_| self.dirty) {
            let (row, text) = logical_line(term, term.grid().cursor.point.line.0);
            let text: Arc<str> = match protected { Some(filter) => filter.clean_text(&text), None => text }.into();
            let hits = if text.is_empty() { Vec::new() } else { matcher(&text) };
            let mut active = BTreeMap::new();
            for hit in hits.into_iter().take(LIMIT) {
                let key = (hit.rule.clone(), hit.start);
                let id = if let Some(id) = self.last.remove(&key) {
                    if let Some(first) = self.entries.front().filter(|_| hit.collect) {
                        let base = first.id;
                        if let Ok(index) = self.entries.binary_search_by_key(&id.wrapping_sub(base), |e| e.id.wrapping_sub(base)) {
                            self.entries[index].text = text.clone();
                        }
                    }
                    id
                } else {
                    self.next = self.next.wrapping_add(1);
                    if hit.notify { self.pending.insert(hit.rule, text.clone()); }
                    if hit.collect {
                        if self.entries.len() == LIMIT {
                            let oldest = self.entries.pop_front().unwrap().id;
                            marks.remove_match(oldest);
                        }
                        let alt = term.mode().contains(TermMode::ALT_SCREEN).then_some((self.screen, row));
                        if alt.is_none() { marks.anchor_match(self.next, row); }
                        self.entries.push_back(MatchedLine { id: self.next, text: text.clone(), time: SystemTime::now(), alt });
                    }
                    self.next
                };
                active.insert(key, id);
            }
            self.last = active;
        }
        self.dirty = false;
        if end { self.last.clear(); }
    }
}

impl Terminal {
    pub fn watch_lines(&mut self, matcher: Option<Matcher>) {
        if self.matched_lines.is_none() && matcher.is_none() { return; }
        let monitor = self.matched_lines.get_or_insert_with(Default::default);
        monitor.matcher = matcher;
        monitor.last.clear();
        monitor.pending.clear();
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
