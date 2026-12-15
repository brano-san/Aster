use crate::app::{App, Effect};
use crate::input::{Key, Mods};
use crate::panes::PaneId;
use aster_vt::{Column, Line, Point, SelectionType, Side, Terminal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CopyMode {
    pub pane: PaneId,
    pub line: i32,
    pub col: usize,
    pub kind: Option<SelectionType>,
}

#[cfg(test)]
thread_local! { static REPEAT_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[derive(Default)]
pub(crate) struct CopySearch {
    pub prompt: Option<(bool, String)>,
    last: Option<(bool, String)>,
    prepared: Option<Box<aster_vt::selection_search::Prepared>>,
    miss: Option<(u64, u64, i32, usize, bool)>,
}

impl CopySearch {
    fn scan(&mut self, shared: &crate::app::Shared, generation: u64, mode: CopyMode, query: &str, backwards: bool) -> Option<(u64, Option<Point>)> {
        use aster_vt::selection_search::{Prepared, Step};
        let seq = {
            let vt = shared.lock();
            let seq = vt.seq();
            if self.miss == Some((generation, seq, mode.line, mode.col, backwards)) { return Some((seq, None)); }
            let (top, bottom) = vt.buffer_lines();
            let skipped = if backwards { bottom - mode.line } else { mode.line - top };
            if (skipped.max(0) as usize).saturating_mul(vt.size().cols) >= 8192 { return None; }
            seq
        };
        if self.prepared.is_none() { self.prepared = Some(Box::new(Prepared::new(query)?)); }
        let mut cursor = self.prepared.as_mut()?.cursor(&shared.lock(), mode.line, mode.col, backwards);
        loop {
            let step = cursor.step(&shared.lock());
            match step {
                Step::Pending => {}
                Step::Changed => return None,
                Step::Absent => return Some((seq, None)),
                Step::Found(point) => return Some((seq, Some(point))),
            }
        }
    }
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn char_at(cols: &[usize], col: usize) -> usize {
    cols.iter().rposition(|&c| c <= col).unwrap_or(0)
}

pub(crate) fn next_word(terminal: &Terminal, line: i32, col: usize) -> (i32, usize) {
    let (_, bottom) = terminal.buffer_lines();
    let (text, cols) = terminal.row_text(line);
    let chars: Vec<char> = text.chars().collect();
    let start = char_at(&cols, col);
    if let Some(i) = (start + 1..chars.len()).find(|&i| word_char(chars[i]) && !word_char(chars[i - 1])) {
        return (line, cols[i]);
    }
    let mut at = line + 1;
    while at <= bottom {
        let (text, cols) = terminal.row_text(at);
        if let Some(i) = text.chars().position(word_char) {
            return (at, cols[i]);
        }
        at += 1;
    }
    (line, col)
}

pub(crate) fn previous_word(terminal: &Terminal, line: i32, col: usize) -> (i32, usize) {
    let (top, _) = terminal.buffer_lines();
    let (text, cols) = terminal.row_text(line);
    let chars: Vec<char> = text.chars().collect();
    let start = char_at(&cols, col);
    if let Some(i) = (0..start).rev().find(|&i| word_char(chars[i]) && (i == 0 || !word_char(chars[i - 1]))) {
        return (line, cols[i]);
    }
    let mut at = line - 1;
    while at >= top {
        let (text, cols) = terminal.row_text(at);
        let chars: Vec<char> = text.chars().collect();
        if let Some(i) = (0..chars.len()).rev().find(|&i| word_char(chars[i]) && (i == 0 || !word_char(chars[i - 1]))) {
            return (at, cols[i]);
        }
        at -= 1;
    }
    (line, col)
}

fn line_end(terminal: &Terminal, line: i32) -> usize {
    let (text, cols) = terminal.row_text(line);
    let len = text.trim_end().chars().count();
    if len == 0 { 0 } else { cols[len - 1] }
}

impl App {
    pub(crate) fn copy_mode_active(&self) -> bool {
        self.copy_mode.is_some_and(|mode| Some(mode.pane) == self.focused_pane())
    }

    pub(crate) fn start_copy_mode(&mut self) {
        let Some(pane) = self.focused_pane() else { return };
        let Some(terminal) = self.terminal(pane) else { return };
        let (line, col) = {
            let terminal = terminal.lock();
            let cursor = terminal.cursor();
            (cursor.line as i32 - terminal.display_offset() as i32, cursor.col)
        };
        self.cancel_quick_selection();
        self.copy_search = CopySearch::default();
        self.copy_mode = Some(CopyMode { pane, line, col, kind: None });
        self.dirty = true;
    }

    pub(crate) fn stop_copy_mode(&mut self, clear: bool) {
        let Some(mode) = self.copy_mode.take() else { return };
        self.copy_search = CopySearch::default();
        if clear {
            if let Some(terminal) = self.terminal(mode.pane) {
                terminal.lock().clear_selection();
            }
        }
        self.dirty = true;
    }

    fn copy_mode_move(&mut self, place: impl FnOnce(&Terminal, i32, usize) -> (i32, usize)) {
        let Some(mut mode) = self.copy_mode else { return };
        let Some(terminal) = self.terminal(mode.pane) else { return self.stop_copy_mode(false) };
        let mut terminal = terminal.lock();
        let (top, bottom) = terminal.buffer_lines();
        let cols = terminal.size().cols;
        let (line, col) = place(&terminal, mode.line, mode.col);
        mode.line = line.clamp(top, bottom);
        mode.col = col.min(cols.saturating_sub(1));
        terminal.reveal_line(mode.line);
        if mode.kind.is_some() {
            terminal.update_selection(Point::new(Line(mode.line), Column(mode.col)), Side::Right);
        }
        drop(terminal);
        self.copy_mode = Some(mode);
        self.dirty = true;
    }

    fn copy_mode_select(&mut self, kind: SelectionType) {
        let Some(mut mode) = self.copy_mode else { return };
        let Some(terminal) = self.terminal(mode.pane) else { return };
        let mut terminal = terminal.lock();
        if mode.kind == Some(kind) {
            terminal.clear_selection();
            mode.kind = None;
        } else {
            let point = Point::new(Line(mode.line), Column(mode.col));
            terminal.start_selection(kind, point, Side::Left);
            terminal.update_selection(point, Side::Right);
            mode.kind = Some(kind);
        }
        drop(terminal);
        self.copy_mode = Some(mode);
        self.dirty = true;
    }

    fn copy_mode_yank(&mut self) {
        let Some(mode) = self.copy_mode else { return };
        let Some(terminal) = self.terminal(mode.pane) else { return };
        let text = {
            let mut terminal = terminal.lock();
            if self.secret_patterns.is_some() && !terminal.has_selection() {
                let end = line_end(&terminal, mode.line);
                terminal.start_selection(SelectionType::Simple, Point::new(Line(mode.line), Column(0)), Side::Left);
                terminal.update_selection(Point::new(Line(mode.line), Column(end)), Side::Right);
            }
            self.selection_mask(&terminal).text(&terminal).unwrap_or_else(|| terminal.row_text(mode.line).0.trim_end().to_owned())
        };
        if !text.is_empty() {
            self.push(Effect::SetPrimarySelection(text.clone()));
            self.push(Effect::SetClipboard(text));
        }
        self.stop_copy_mode(true);
    }

    fn copy_mode_page(&mut self, down: bool, half: bool) {
        let rows = self.terminal(self.copy_mode.map_or(0, |m| m.pane)).map_or(24, |t| t.lock().size().rows as i32);
        let step = if half { (rows / 2).max(1) } else { (rows - 1).max(1) };
        self.copy_mode_move(|_, line, col| (if down { line + step } else { line - step }, col));
    }

    fn copy_mode_prompt(&mut self, older: bool) {
        let Some(mode) = self.copy_mode else { return };
        let Some(terminal) = self.terminal(mode.pane) else { return };
        let jumped = {
            let mut terminal = terminal.lock();
            terminal.jump_prompt(older).then(|| -(terminal.display_offset() as i32))
        };
        if let Some(line) = jumped {
            self.copy_mode_move(|_, _, _| (line, 0));
        }
    }

    fn copy_mode_repeat(&mut self, opposite: bool) {
        let Some(mode) = self.copy_mode else { return };
        let Some(pane) = self.panes.get(&mode.pane) else { return };
        let generation = pane.generation;
        let Some((backwards, query)) = self.copy_search.last.take() else { return };
        let result = self.copy_search.scan(&pane.terminal, generation, mode, &query, backwards ^ opposite);
        let mut miss = self.copy_search.miss.take();
        self.copy_mode_move(|term, line, col| {
            let key = (generation, term.seq(), line, col, backwards ^ opposite);
            if miss == Some(key) { return (line, col); }
            #[cfg(test)]
            REPEAT_SCANS.set(REPEAT_SCANS.get() + 1);
            let found = match result {
                Some((seq, result)) if seq == term.seq() => result,
                _ => term.selection_search(&query, line, col, backwards ^ opposite),
            };
            miss = found.is_none().then_some(key);
            found.map_or((line, col), |p| (p.line.0, p.column.0))
        });
        self.copy_search.last = Some((backwards, query));
        self.copy_search.miss = miss;
    }

    pub(crate) fn copy_mode_key(&mut self, key: Key, mods: Mods) -> bool {
        if !self.copy_mode_active() {
            return false;
        }
        if let Some((_, query)) = &mut self.copy_search.prompt {
            match key {
                Key::Escape => self.copy_search.prompt = None,
                Key::Enter => {
                    if let Some((backwards, text)) = self.copy_search.prompt.take() {
                        if !text.is_empty() {
                            self.copy_search.miss = None;
                            self.copy_search.prepared = None;
                            self.copy_search.last = Some((backwards, text));
                        } else if let Some((direction, _)) = &mut self.copy_search.last {
                            *direction = backwards;
                        }
                        self.copy_mode_repeat(false);
                    }
                }
                Key::Backspace => { query.pop(); }
                _ => {}
            }
            self.swallow_control = true;
            self.dirty = true;
            return true;
        }
        match key {
            Key::Escape => self.stop_copy_mode(true),
            Key::Enter => self.copy_mode_yank(),
            Key::Left => self.copy_mode_move(|_, line, col| (line, col.saturating_sub(1))),
            Key::Right => self.copy_mode_move(|_, line, col| (line, col + 1)),
            Key::Up => self.copy_mode_move(|_, line, col| (line - 1, col)),
            Key::Down => self.copy_mode_move(|_, line, col| (line + 1, col)),
            Key::Home => self.copy_mode_move(|_, line, _| (line, 0)),
            Key::End => self.copy_mode_move(|t, line, _| (line, line_end(t, line))),
            Key::PageUp => self.copy_mode_page(false, false),
            Key::PageDown => self.copy_mode_page(true, false),
            Key::Char('V') if mods.ctrl => self.copy_mode_select(SelectionType::Block),
            Key::Char('U') if mods.ctrl => self.copy_mode_page(false, true),
            Key::Char('D') if mods.ctrl => self.copy_mode_page(true, true),
            Key::Char('C') if mods.ctrl => self.copy_mode_yank(),
            Key::Char(_) | Key::Space if !mods.ctrl && !mods.alt => return true,
            _ if mods.ctrl || mods.alt => return false,
            _ => {}
        }
        self.swallow_control = true;
        true
    }

    pub(crate) fn copy_mode_char(&mut self, c: char) -> bool {
        if !self.copy_mode_active() {
            return false;
        }
        if let Some((_, query)) = &mut self.copy_search.prompt {
            if !c.is_control() { query.push(c); }
            self.dirty = true;
            return true;
        }
        match c {
            'h' => self.copy_mode_move(|_, line, col| (line, col.saturating_sub(1))),
            'l' => self.copy_mode_move(|_, line, col| (line, col + 1)),
            'k' => self.copy_mode_move(|_, line, col| (line - 1, col)),
            'j' => self.copy_mode_move(|_, line, col| (line + 1, col)),
            'w' => self.copy_mode_move(next_word),
            'b' => self.copy_mode_move(previous_word),
            '%' => self.copy_mode_move(|t, line, col| t.matching_bracket(Point::new(Line(line), Column(col)))
                .map_or((line, col), |p| (p.line.0, p.column.0))),
            'e' | 'E' => self.copy_mode_move(|t, line, col| t.word_end(Point::new(Line(line), Column(col)), c == 'E')
                .map_or((line, col), |p| (p.line.0, p.column.0))),
            '0' | '^' => self.copy_mode_move(|_, line, _| (line, 0)),
            '$' => self.copy_mode_move(|t, line, _| (line, line_end(t, line))),
            'g' => self.copy_mode_move(|t, _, _| (t.buffer_lines().0, 0)),
            'G' => self.copy_mode_move(|t, _, _| (t.buffer_lines().1, 0)),
            '{' | '[' => self.copy_mode_prompt(true),
            '}' | ']' => self.copy_mode_prompt(false),
            'v' | ' ' => self.copy_mode_select(SelectionType::Simple),
            'V' => self.copy_mode_select(SelectionType::Lines),
            'y' => self.copy_mode_yank(),
            'q' => self.stop_copy_mode(true),
            '/' | '?' => {
                self.copy_search.prompt = Some((c == '?', String::new()));
                self.dirty = true;
            }
            'n' | 'N' => self.copy_mode_repeat(c == 'N'),
            _ => {}
        }
        true
    }
}

#[cfg(test)]
#[path = "../test/copy_mode.rs"]
mod tests;
