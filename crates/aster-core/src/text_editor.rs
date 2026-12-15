use crate::input::{Key, Mods};
use std::ops::Range;
use std::collections::VecDeque;

const HISTORY_LIMIT: usize = 128;
const HISTORY_BYTES: usize = 16 * 1024 * 1024;

fn changed(old: &str, new: &str) -> (usize, usize) {
    let shorter = old.len().min(new.len());
    if old.starts_with(new) || new.starts_with(old) { return (shorter, 0); }
    let mut prefix = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(prefix) { prefix -= 1; }
    let mut suffix = old[prefix..].bytes().rev().zip(new[prefix..].bytes().rev()).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(old.len() - suffix) { suffix -= 1; }
    (prefix, suffix)
}

#[derive(Clone, Debug)]
struct Edit {
    start: usize,
    removed: String,
    inserted: usize,
    after: usize,
    cursor: usize,
    anchor: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TextEditor {
    text: String,
    cursor: usize,
    anchor: Option<usize>,
    preferred_column: Option<usize>,
    starts: Vec<usize>,
    pub top: usize,
    pub left: usize,
    undo: VecDeque<Edit>,
    redo: VecDeque<Edit>,
    history_bytes: usize,
}

impl TextEditor {
    pub fn new(text: &str) -> Self {
        Self::verbatim(text.replace("\r\n", "\n"))
    }

    pub fn verbatim(text: String) -> Self {
        let starts = text.match_indices('\n').map(|(i, _)| i + 1).collect();
        Self { text, starts, ..Self::default() }
    }

    fn update_lines(&mut self, range: &Range<usize>, text: &str) {
        let first = self.starts.partition_point(|&i| i <= range.start);
        let last = self.starts.partition_point(|&i| i <= range.end);
        if range.len() != text.len() {
            for i in &mut self.starts[last..] { *i = *i - range.len() + text.len(); }
        }
        self.starts.splice(first..last, text.match_indices('\n').map(|(i, _)| range.start + i + 1));
        if self.starts.capacity() > 4096 && self.starts.len() < self.starts.capacity() / 4 {
            self.starts.shrink_to_fit();
        }
    }

    pub fn replace_selection(&mut self, text: &str) -> bool { self.replace(self.selection(), text) }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn selection(&self) -> Range<usize> {
        let anchor = self.anchor.unwrap_or(self.cursor);
        anchor.min(self.cursor)..anchor.max(self.cursor)
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    fn start(&self, row: usize) -> usize {
        if row == 0 { 0 } else { self.starts[row - 1] }
    }

    pub fn lines_from(&self, row: usize) -> impl Iterator<Item = (usize, &str)> {
        (row..self.line_count()).map(|i| {
            let start = self.start(i);
            let end = self.starts.get(i).map_or(self.text.len(), |next| next - 1);
            (start, &self.text[start..end])
        })
    }

    fn line_count(&self) -> usize { self.starts.len() + 1 }

    pub fn cursor_position(&self) -> (usize, usize) {
        let row = self.starts.partition_point(|&i| i <= self.cursor);
        (row, self.text[self.start(row)..self.cursor].chars().count())
    }

    fn offset(&self, row: usize, col: usize) -> usize {
        self.lines_from(row).next().map_or(self.text.len(), |(start, line)| {
            start + line.char_indices().nth(col).map_or(line.len(), |(index, _)| index)
        })
    }

    fn move_to(&mut self, offset: usize, extend: bool) {
        self.anchor = if extend { Some(self.anchor.unwrap_or(self.cursor)) } else { None };
        self.cursor = offset;
        self.preferred_column = None;
    }

    pub fn place_cursor(&mut self, row: usize, col: usize, extend: bool) {
        self.move_to(self.offset(row, col), extend);
    }

    pub fn reveal_cursor(&mut self, rows: usize, cols: usize) {
        let (row, col) = self.cursor_position();
        self.top = self.top.clamp(row.saturating_sub(rows.saturating_sub(1)), row);
        self.left = self.left.clamp(col.saturating_sub(cols.saturating_sub(1)), col);
    }

    pub fn scroll(&mut self, lines: isize, rows: usize) {
        self.top = self.top.saturating_add_signed(lines).min(self.line_count().saturating_sub(rows.max(1)));
    }

    fn replace(&mut self, range: Range<usize>, text: &str) -> bool {
        if self.text[range.clone()] == *text {
            self.move_to(range.start + text.len(), false);
            return false;
        }
        let after = range.start + text.len();
        let (prefix, suffix) = changed(&self.text[range.clone()], text);
        let range = range.start + prefix..range.end - suffix;
        let text = &text[prefix..text.len() - suffix];
        self.update_lines(&range, text);
        let start = range.start;
        let removed = if range == (0..self.text.len()) {
            std::mem::replace(&mut self.text, text.to_owned())
        } else {
            let removed = self.text[range.clone()].to_owned();
            self.text.replace_range(range, text);
            removed
        };
        let edit = Edit { start, removed, inserted: text.len(), after, cursor: self.cursor, anchor: self.anchor };
        self.move_to(after, false);
        for discarded in self.redo.drain(..) { self.history_bytes -= discarded.removed.capacity(); }
        self.remember(edit, false);
        true
    }

    pub fn insert(&mut self, text: &str) -> bool {
        if text.contains('\r') {
            return self.replace(self.selection(), &text.replace("\r\n", "\n").replace('\r', "\n"));
        }
        self.replace(self.selection(), text)
    }

    fn remember(&mut self, edit: Edit, redo: bool) {
        let (target, other) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let size = edit.removed.capacity();
        while self.history_bytes + size > HISTORY_BYTES || target.len() + other.len() >= HISTORY_LIMIT {
            let Some(discarded) = other.pop_front().or_else(|| target.pop_front()) else { break };
            self.history_bytes -= discarded.removed.capacity();
        }
        self.history_bytes += size;
        target.push_back(edit);
    }

    fn undo(&mut self, redo: bool) -> bool {
        let history = if redo { &mut self.redo } else { &mut self.undo };
        let Some(mut edit) = history.pop_back() else { return false };
        self.history_bytes -= edit.removed.capacity();
        let range = edit.start..edit.start + edit.inserted;
        self.update_lines(&range, &edit.removed);
        edit.inserted = edit.removed.len();
        if range == (0..self.text.len()) {
            std::mem::swap(&mut self.text, &mut edit.removed);
        } else {
            let next = self.text[range.clone()].to_owned();
            self.text.replace_range(range, &edit.removed);
            edit.removed = next;
        }
        if redo {
            self.move_to(edit.after, false);
        } else {
            self.move_to(edit.cursor, false);
            self.anchor = edit.anchor;
        }
        self.remember(edit, !redo);
        true
    }

    fn previous(&self) -> usize {
        self.text[..self.cursor].char_indices().next_back().map_or(0, |(offset, _)| offset)
    }

    fn next(&self) -> usize {
        self.cursor + self.text[self.cursor..].chars().next().map_or(0, char::len_utf8)
    }

    fn vertical(&mut self, movement: isize, select: bool) {
        let (row, col) = self.cursor_position();
        let target = row.saturating_add_signed(movement).min(self.line_count() - 1);
        let wanted = self.preferred_column.unwrap_or(col);
        self.place_cursor(target, wanted, select);
        self.preferred_column = Some(wanted);
    }

    pub fn key(&mut self, key: Key, mods: Mods, rows: usize, writable: bool) -> bool {
        let selection = self.selection();
        match key {
            Key::Char('A') if mods.ctrl => {
                self.move_to(self.text.len(), false);
                self.anchor = Some(0);
            }
            Key::Char('Z') if mods.ctrl && writable => return self.undo(mods.shift),
            Key::Char('Y') if mods.ctrl && writable => return self.undo(true),
            Key::Backspace if writable => return self.replace(if selection.is_empty() { self.previous()..self.cursor } else { selection }, ""),
            Key::Delete if writable => return self.replace(if selection.is_empty() { self.cursor..self.next() } else { selection }, ""),
            Key::Enter if writable && !mods.ctrl => return self.insert("\n"),
            Key::Tab if writable && !mods.ctrl => return self.insert("    "),
            Key::Left => self.move_to(if !mods.shift && !selection.is_empty() { selection.start } else { self.previous() }, mods.shift),
            Key::Right => self.move_to(if !mods.shift && !selection.is_empty() { selection.end } else { self.next() }, mods.shift),
            Key::Up => self.vertical(-1, mods.shift),
            Key::Down => self.vertical(1, mods.shift),
            Key::PageUp => self.vertical(-(rows as isize), mods.shift),
            Key::PageDown => self.vertical(rows as isize, mods.shift),
            Key::Home if mods.ctrl => self.move_to(0, mods.shift),
            Key::End if mods.ctrl => self.move_to(self.text.len(), mods.shift),
            Key::Home => self.place_cursor(self.cursor_position().0, 0, mods.shift),
            Key::End => self.place_cursor(self.cursor_position().0, usize::MAX, mods.shift),
            _ => {}
        }
        false
    }
}

pub(crate) fn delete_last_word(query: &mut String) {
    let cut = query.trim_end().char_indices().rev().find(|(_, c)| c.is_whitespace()).map_or(0, |(i, c)| i + c.len_utf8());
    query.truncate(cut);
}

#[cfg(test)]
#[path = "../test/text_editor.rs"]
mod tests;
