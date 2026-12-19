use crate::command_marks::{CommandEvent, Marks};
use crate::osc::CommandMark;
use crate::{Line, Listener, TermMode, VtEvent};
use alacritty_terminal::grid::{BidirectionalIterator, Dimensions, GridCell};
use alacritty_terminal::index::{Column, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::vte::ansi::*;
use alacritty_terminal::vte::ansi::cursor_icon::CursorIcon;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use unicode_width::UnicodeWidthChar;

pub(crate) struct HandlerWithMarks<'a> {
    pub(crate) clusters: &'a mut crate::graphemes::Clusters,
    pub(crate) progress: &'a mut crate::output_progress::OutputProgress,
    pub(crate) detect_progress: bool,
    pub(crate) history_coordinates: &'a mut (u64, i64),
    pub(crate) grid_mask: &'a mut crate::protected_cells::GridMask,
    pub(crate) private: bool,
    pub(crate) search: Option<&'a mut crate::search::Search>,
    pub(crate) term: &'a mut Term<Listener>,
    pub(crate) graphics: &'a mut crate::graphics::Graphics,
    pub(crate) archive: &'a mut crate::archive::Archive,
    pub(crate) scrollback: usize,
    pub(crate) rewind: &'a mut crate::rewind::Ring,
    pub(crate) marks: &'a mut Marks,
    pub(crate) region: &'a mut Range<i32>,
    pub(crate) deferred: &'a mut DeferredMarks,
    pub(crate) listener: &'a Listener,
    pub(crate) output_seq: u64,
    pub(crate) keyboard: &'a mut KeyboardStacks,
    pub(crate) announcements: Option<&'a mut VecDeque<char>>,
    pub(crate) protected: Option<&'a crate::protected_output::ProtectedOutput>,
    pub(crate) matched: Option<&'a mut crate::matched_lines::Monitor>,
    pub(crate) inspection: Option<&'a mut crate::inspection::Inspection>,
}

const DEFERRED_TITLE: &str = "\u{10ffff}ASTER_OSC_133_";

#[derive(Default)]
pub(crate) struct DeferredMarks(VecDeque<(u64, CommandMark, bool, Option<String>)>);

#[derive(Default)]
pub(crate) struct KeyboardStacks([VecDeque<KeyboardModes>; 2]);

impl HandlerWithMarks<'_> {
    fn repair_wide_cells(&mut self) {
        let bg = self.term.grid().cursor.template.bg;
        let line = self.term.grid().cursor.point.line;
        let row = &mut self.term.grid_mut()[line][..];
        let last = row.len() - 1;
        for column in 0..row.len() {
            let flags = row[column].flags;
            let broken = flags.contains(crate::Flags::WIDE_CHAR) && !row.get(column + 1).is_some_and(|next| next.flags.contains(crate::Flags::WIDE_CHAR_SPACER))
                || flags.contains(crate::Flags::WIDE_CHAR_SPACER) && (column == 0 || !row[column - 1].flags.contains(crate::Flags::WIDE_CHAR))
                || flags.contains(crate::Flags::LEADING_WIDE_CHAR_SPACER) && column != last;
            if broken { row[column] = bg.into(); }
        }
    }

    fn input_cell(&mut self, c: char) {
        let alt = self.term.mode().contains(TermMode::ALT_SCREEN);
        if self.matched.as_ref().is_some_and(|m| m.deferred) && self.term.grid().cursor.input_needs_wrap && !self.term.mode().contains(TermMode::LINE_WRAP) { self.before_overwrite(); }
        let placed = self.graphics.placed(alt);
        let cursor = &self.term.grid().cursor;
        let scrolls = self.at_scroll_bottom() && (cursor.input_needs_wrap || !c.is_ascii() && cursor.point.column == self.term.last_column())
            && self.term.mode().contains(TermMode::LINE_WRAP)
            && (c.is_ascii() || c.width().is_some_and(|width| if cursor.input_needs_wrap { width > 0 } else { width == 2 }));
        if let Some(monitor) = &mut self.matched { monitor.dirty = true; }
        if scrolls { self.archive_scroll(self.region.start, 1); }
        self.marks.printed_input(self.term, c);
        if !c.is_ascii() && c.width() == Some(0) {
            let at = crate::graphemes::Clusters::previous(self.term).unwrap_or(self.term.grid().cursor.point);
            self.clusters.combine(&mut self.term.grid_mut()[at],c);
        } else {
            self.term.input(c);
            if self.term.mode().contains(TermMode::INSERT) { self.repair_wide_cells(); }
        }
        if self.detect_progress && !alt && !self.marks.prompt_open { self.progress.input(self.term, c); }
        if self.private && c.width() == Some(0) {
            let at = crate::graphemes::Clusters::previous(self.term).unwrap_or(self.term.grid().cursor.point);
            self.term.grid_mut()[at].flags.insert(crate::protected_output::PRIVATE);
        } else if self.private {
            let grid = self.term.grid_mut();
            let point = grid.cursor.point;
            let end = point.column.0 + usize::from(grid.cursor.input_needs_wrap);
            for column in end.saturating_sub(c.width().unwrap_or(1).max(1))..end {
                grid[point.line][Column(column)].flags.insert(crate::protected_output::PRIVATE);
            }
        }
        if scrolls { self.shift(self.region.start, -1); }
        if self.private && self.grid_mask.byte.is_some() && c.width().is_some_and(|w| w>0) {
            let cursor = &self.term.grid().cursor;
            let end = cursor.point.column.0 + usize::from(cursor.input_needs_wrap);
            for col in end.saturating_sub(c.width().unwrap_or(1))..end {
                let point = Point::new(self.term.grid().cursor.point.line,Column(col));
                self.grid_mask.mark(self.term,point);
            }
        }
        if placed {
            let cursor = &self.term.grid().cursor;
            let end = cursor.point.column.0 + usize::from(cursor.input_needs_wrap);
            let width = c.width().unwrap_or(0);
            self.graphics.overwrite(alt, cursor.point.line.0, end.saturating_sub(width), width);
        }
    }

    pub(crate) fn observe_line(&mut self, end: bool) {
        let queue = self.announcements.as_deref_mut().filter(|q| end && q.len()<500);
        if let Some(monitor) = &mut self.matched {
            monitor.observe(self.term,self.marks,self.protected,end,queue);
        } else if let Some(queue) = queue {
            let (_,line) = crate::matched_lines::logical_line(self.term,self.term.grid().cursor.point.line.0);
            let text = self.protected.map_or(std::borrow::Cow::Borrowed(line.as_str()),|p| p.clean_line(&line));
            crate::matched_lines::announce(queue,&text);
        }
    }

    fn before_overwrite(&mut self) {
        if self.matched.as_ref().is_some_and(|m| m.deferred) { self.observe_line(false); }
        if let Some(monitor) = &mut self.matched { monitor.invalidate(); }
    }

    fn keyboard_stack(&mut self) -> &mut VecDeque<KeyboardModes> {
        &mut self.keyboard.0[usize::from(self.term.mode().contains(TermMode::ALT_SCREEN))]
    }

    fn apply_keyboard_top(&mut self) {
        let mode = self.keyboard_stack().back().copied().unwrap_or(KeyboardModes::NO_MODE);
        self.term.pop_keyboard_modes(1);
        self.term.push_keyboard_mode(mode);
    }

    pub(crate) fn command_mark(&mut self, mark: CommandMark, notify: bool, cwd: Option<&str>) {
        let Some(event) = self.marks.event(self.term, mark, cwd, self.protected).filter(|_| notify) else { return };
        let output_seq = self.output_seq;
        let event = match event {
            CommandEvent::Started => VtEvent::CommandStarted { output_seq },
            CommandEvent::Finished(code, record) => {
                if let Some(record) = record { (self.listener.sink)(VtEvent::CommandRecorded(record)); }
                VtEvent::CommandFinished { code, output_seq }
            }
        };
        (self.listener.sink)(event);
    }

    pub(crate) fn defer_command_mark(&mut self, mark: CommandMark, notify: bool, cwd: Option<&str>) -> Vec<u8> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        if self.deferred.0.len() >= 1024 { return Vec::new(); }
        let cwd = cwd.filter(|s| matches!(mark, CommandMark::Output(None)) && s.len() <= 4096);
        self.deferred.0.push_back((id, mark, notify, cwd.map(str::to_owned)));
        format!("\x1b]2;{DEFERRED_TITLE}{id}\x07").into_bytes()
    }

    fn tracking(&self) -> bool {
        self.marks.positions_present() && !self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    fn archive_scroll(&mut self, from: i32, rows: usize) {
        if from == 0 && self.archive.enabled() {
            let removed = (self.term.history_size() + rows).saturating_sub(self.scrollback);
            self.archive.evicted(self.term, removed, self.protected);
        }
    }

    fn at_scroll_bottom(&self) -> bool {
        self.term.grid().cursor.point.line.0 + 1 == self.region.end
    }

    fn shift(&mut self, from: i32, delta: i32) {
        let alt = self.term.mode().contains(TermMode::ALT_SCREEN);
        if !alt && from == 0 && delta < 0 {
            self.history_coordinates.1 -= i64::from(delta);
            if let Some(search) = &mut self.search { search.scrolled -= i64::from(delta); }
        }
        if let Some(monitor) = &mut self.matched { monitor.shifted(from,delta); }
        self.grid_mask.shifted(delta);
        self.graphics.shift(alt, from..self.region.end, delta, self.term.history_size());
        if self.tracking() {
            let region = from..self.region.end;
            self.marks.shift(region, delta, self.term.history_size(), self.term.screen_lines() as i32);
        }
    }

    fn column_mode(&mut self, mode: PrivateMode) {
        if mode == PrivateMode::Named(NamedPrivateMode::ColumnMode) {
            *self.region = 0..self.term.screen_lines() as i32;
        }
    }
}

macro_rules! forward {
    ($($name:ident($($arg:ident: $kind:ty),*);)*) => {$(
        fn $name(&mut self, $($arg: $kind),*) {
            self.term.$name($($arg),*);
        }
    )*};
}

impl Handler for HandlerWithMarks<'_> {
    fn push_keyboard_mode(&mut self, mode: KeyboardModes) {
        let stack = self.keyboard_stack();
        if stack.len() == 32 { stack.pop_front(); }
        stack.push_back(mode);
        self.apply_keyboard_top();
    }

    fn pop_keyboard_modes(&mut self, count: u16) {
        let stack = self.keyboard_stack();
        stack.truncate(stack.len().saturating_sub(usize::from(count)));
        self.apply_keyboard_top();
    }

    fn set_keyboard_mode(&mut self, flags: KeyboardModes, behavior: KeyboardModesApplyBehavior) {
        let stack = self.keyboard_stack();
        let current = stack.pop_back().unwrap_or(KeyboardModes::NO_MODE);
        stack.push_back(match behavior {
            KeyboardModesApplyBehavior::Replace => flags,
            KeyboardModesApplyBehavior::Union => current.union(flags),
            KeyboardModesApplyBehavior::Difference => current.difference(flags),
        });
        self.apply_keyboard_top();
    }

    fn set_title(&mut self, title: Option<String>) {
        let id = title.as_deref().and_then(|title| title.strip_prefix(DEFERRED_TITLE))
            .and_then(|id| id.parse::<u64>().ok());
        if self.deferred.0.front().is_some_and(|(next, ..)| Some(*next) == id) {
            let (_, mark, notify, cwd) = self.deferred.0.pop_front().unwrap();
            self.command_mark(mark, notify, cwd.as_deref());
        } else {
            if let Some(trace) = &mut self.inspection { trace.event(format!("title {}", crate::inspection::preview(title.as_deref().unwrap_or_default(), self.protected))); }
            let title = match self.protected.filter(|_| self.private) {
                Some(filter) => title.map(|s| filter.clean_title(&s)),
                None => title,
            };
            self.term.set_title(title);
        }
    }

    fn input(&mut self, c: char) {
        use crate::graphemes::{Clusters, Input};
        match self.clusters.input(self.term, c) {
            Input::Discard => {}
            Input::Extend(point, width) => {
                let old = &self.term.grid()[point];
                let wide = old.flags.contains(crate::Flags::WIDE_CHAR);
                if wide == (width == 2) {
                    let cell = &mut self.term.grid_mut()[point];
                    self.clusters.combine(cell,c);
                    if self.private { cell.flags.insert(crate::protected_output::PRIVATE); }
                } else {
                    let mut cell = old.clone();
                    cell.push_zerowidth(c);
                    cell.flags.set(crate::Flags::WIDE_CHAR, width == 2);
                    if self.private { cell.flags.insert(crate::protected_output::PRIVATE); }
                    self.term.grid_mut().cursor.point = point;
                    self.term.grid_mut().cursor.input_needs_wrap = false;
                    self.input_cell(if width == 2 { '\u{3000}' } else { ' ' });
                    if let Some(start) = Clusters::previous(self.term) {
                        self.term.grid_mut()[start] = cell;
                        self.clusters.last = Some(start);
                    }
                }
            }
            Input::Base => {
                self.input_cell(c);
                if self.clusters.enabled() { self.clusters.start(self.term); }
            }
        }
    }

    fn carriage_return(&mut self) { self.before_overwrite(); self.clusters.last = None; self.progress.boundary(); self.term.carriage_return(); }

    fn put_tab(&mut self, count: u16) {
        self.progress.boundary();
        let scrolls = self.at_scroll_bottom() && self.term.grid().cursor.input_needs_wrap
            && self.term.mode().contains(TermMode::LINE_WRAP);
        if scrolls { self.archive_scroll(self.region.start, 1); }
        self.term.put_tab(count);
        if scrolls { self.shift(self.region.start, -1); }
    }

    fn linefeed(&mut self) {
        self.progress.clear_detected();
        let scrolls = self.at_scroll_bottom();
        self.observe_line(true);
        if scrolls { self.archive_scroll(self.region.start, 1); }
        self.term.linefeed();
        if scrolls { self.shift(self.region.start, -1); }
    }

    fn newline(&mut self) {
        self.progress.clear_detected();
        let scrolls = self.at_scroll_bottom();
        self.observe_line(true);
        if scrolls { self.archive_scroll(self.region.start, 1); }
        self.term.newline();
        if scrolls { self.shift(self.region.start, -1); }
    }

    fn scroll_up(&mut self, count: usize) {
        self.observe_line(true);
        let count = count.min((self.region.end - self.region.start) as usize);
        self.archive_scroll(self.region.start, count);
        self.term.scroll_up(count);
        self.shift(self.region.start, -(count as i32));
    }

    fn scroll_down(&mut self, count: usize) {
        self.before_overwrite();
        self.term.scroll_down(count);
        let count = count.min((self.region.end - self.region.start) as usize);
        self.shift(self.region.start, count as i32);
    }

    fn reverse_index(&mut self) {
        self.before_overwrite();
        let scrolls = self.term.grid().cursor.point.line.0 == self.region.start;
        self.term.reverse_index();
        if scrolls { self.shift(self.region.start, 1); }
    }

    fn insert_blank_lines(&mut self, count: usize) {
        self.before_overwrite();
        let from = self.term.grid().cursor.point.line.0;
        self.term.insert_blank_lines(count);
        if self.region.contains(&from) {
            self.shift(from, count.min((self.region.end - from) as usize) as i32);
        }
    }

    fn delete_lines(&mut self, count: usize) {
        self.before_overwrite();
        let from = self.term.grid().cursor.point.line.0;
        if self.region.contains(&from) { self.archive_scroll(from, count.min((self.region.end - from) as usize)); }
        self.term.delete_lines(count);
        if self.region.contains(&from) {
            self.shift(from, -(count.min((self.region.end - from) as usize) as i32));
        }
    }

    fn clear_screen(&mut self, mode: ClearMode) {
        self.observe_line(true);
        if matches!(mode, ClearMode::All | ClearMode::Saved) { self.graphics.clear(self.term.mode().contains(TermMode::ALT_SCREEN)); }
        let primary = self.tracking();
        let rows = self.term.screen_lines() as i32;
        let scrolled = if !self.term.mode().contains(TermMode::ALT_SCREEN) && matches!(mode, ClearMode::All) {
            let grid = self.term.grid();
            let mut cells = grid.iter_from(Point::new(Line(rows - 1), Column(self.term.columns())));
            while let Some(cell) = cells.prev() {
                if !cell.is_empty() || cell.point.line.0 < 0 { break; }
            }
            cells.point().line.0 + 1
        } else {
            0
        };
        let clears_history = matches!(mode, ClearMode::Saved);
        self.history_coordinates.1 += i64::from(scrolled.max(0));
        if clears_history { self.history_coordinates.0 = self.history_coordinates.0.wrapping_add(1); }
        self.archive_scroll(0, scrolled.max(0) as usize);
        if clears_history { self.archive.clear(); }
        let below = matches!(mode, ClearMode::Below);
        let line = self.term.grid().cursor.point.line;
        match mode {
            ClearMode::Below => self.marks.erase_input_rows(self.term, line, self.term.bottommost_line()),
            ClearMode::Above => self.marks.erase_input_rows(self.term, Line(0), line),
            ClearMode::All => self.marks.erase_input_rows(self.term, Line(0), self.term.bottommost_line()),
            ClearMode::Saved => {}
        }
        self.term.clear_screen(mode);
        if below { self.marks.trim_input(self.term, true); }
        if let Some(search) = &mut self.search {
            if clears_history { search.reset_index(); } else { search.scrolled += i64::from(scrolled.max(0)); }
        }
        if primary {
            self.marks.shift(0..rows, -scrolled, self.term.history_size(), rows);
            if clears_history { self.marks.retain_history(0, rows as usize); }
        }
    }

    fn reset_state(&mut self) {
        self.clusters.set(false);
        *self.progress = Default::default();
        self.history_coordinates.0 = self.history_coordinates.0.wrapping_add(1);
        self.listener.colors.write().unwrap().subscribed = false;
        self.observe_line(true);
        if let Some(monitor) = &mut self.matched { monitor.screen_changed(); }
        *self.rewind = Default::default();
        self.archive.clear();
        self.graphics.reset();
        if let Some(search) = &mut self.search { search.reset_index(); }
        self.term.reset_state();
        *self.keyboard = Default::default();
        self.marks.reset();
        *self.region = 0..self.term.screen_lines() as i32;
    }

    fn decaln(&mut self) { self.before_overwrite(); self.term.decaln(); }

    fn set_scrolling_region(&mut self, top: usize, bottom: Option<usize>) {
        self.before_overwrite();
        let rows = self.term.screen_lines();
        let bottom = bottom.unwrap_or(rows);
        if top < bottom {
            *self.region = (top.saturating_sub(1).min(rows) as i32)..(bottom.min(rows) as i32);
        }
        self.term.set_scrolling_region(top, Some(bottom));
    }

    fn report_private_mode(&mut self, mode: PrivateMode) {
        if mode == PrivateMode::Unknown(2031) {
            if !self.listener.replaying.load(Ordering::Relaxed) {
                let reply = if self.listener.colors.read().unwrap().subscribed { b"\x1b[?2031;1$y" } else { b"\x1b[?2031;2$y" };
                (self.listener.sink)(VtEvent::Write(reply.to_vec()));
            }
            return;
        }
        if mode != PrivateMode::Unknown(2027) { self.term.report_private_mode(mode); return; }
        if !self.listener.replaying.load(Ordering::Relaxed) {
            let state = if self.clusters.enabled() { 1 } else { 2 };
            (self.listener.sink)(VtEvent::Write(format!("\x1b[?2027;{state}$y").into_bytes()));
        }
    }

    fn set_private_mode(&mut self, mode: PrivateMode) {
        self.before_overwrite();
        if mode == PrivateMode::Unknown(2027) { self.clusters.set(true); return; }
        if mode == PrivateMode::Unknown(2031) { self.listener.colors.write().unwrap().subscribed = true; return; }
        if let Some(trace) = &mut self.inspection { trace.event(format!("set {mode:?}")); }
        let alt = self.term.mode().contains(TermMode::ALT_SCREEN);
        self.term.set_private_mode(mode);
        if alt != self.term.mode().contains(TermMode::ALT_SCREEN) {
            self.history_coordinates.0 = self.history_coordinates.0.wrapping_add(1);
            self.progress.clear_detected();
            if let Some(search) = &mut self.search { search.reset_index(); }
            if let Some(monitor) = &mut self.matched { monitor.screen_changed(); }
        }
        self.column_mode(mode);
    }

    fn unset_private_mode(&mut self, mode: PrivateMode) {
        self.before_overwrite();
        if mode == PrivateMode::Unknown(2027) { self.clusters.set(false); return; }
        if mode == PrivateMode::Unknown(2031) { self.listener.colors.write().unwrap().subscribed = false; return; }
        let old_alt = self.term.mode().contains(TermMode::ALT_SCREEN);
        if let Some(trace) = &mut self.inspection { trace.event(format!("reset {mode:?}")); }
        self.term.unset_private_mode(mode);
        if old_alt && !self.term.mode().contains(TermMode::ALT_SCREEN) {
            self.history_coordinates.0 = self.history_coordinates.0.wrapping_add(1);
            if let Some(search) = &mut self.search { search.reset_index(); }
            self.graphics.clear(true);
            *self.rewind = Default::default();
            if let Some(monitor) = &mut self.matched { monitor.screen_changed(); }
            self.marks.leave_alt(self.term);
        }
        self.column_mode(mode);
    }

    fn set_mode(&mut self, mode: Mode) {
        if let Some(trace) = &mut self.inspection { trace.event(format!("set {mode:?}")); }
        self.term.set_mode(mode);
    }

    fn unset_mode(&mut self, mode: Mode) {
        if let Some(trace) = &mut self.inspection { trace.event(format!("reset {mode:?}")); }
        self.term.unset_mode(mode);
    }

    fn text_area_size_pixels(&mut self) {
        if self.listener.replaying.load(Ordering::Relaxed) { return; }
        let cell = self.listener.cell.load(Ordering::Relaxed);
        let width = self.term.columns() as u64 * u64::from(cell >> 16);
        let height = self.term.screen_lines() as u64 * u64::from(cell & 65535);
        (self.listener.sink)(VtEvent::Write(format!("\x1b[4;{height};{width}t").into_bytes()));
    }

    fn identify_terminal(&mut self, intermediate: Option<char>) {
        if intermediate.is_none() && self.graphics.cap != 0 {
            if !self.listener.replaying.load(Ordering::Relaxed) { (self.listener.sink)(VtEvent::Write(b"\x1b[?6;4c".to_vec())); }
        } else { self.term.identify_terminal(intermediate); }
    }

    fn bell(&mut self) {
        if let Some(trace) = &mut self.inspection { trace.event("bell".into()); }
        self.term.bell();
    }

    fn set_color(&mut self, index: usize, rgb: Rgb) {
        self.term.set_color(index, rgb);
        self.listener.colors.write().unwrap().overrides[index] = Some(rgb);
    }

    fn reset_color(&mut self, index: usize) {
        self.term.reset_color(index);
        self.listener.colors.write().unwrap().overrides[index] = None;
    }

    fn clipboard_store(&mut self, clipboard: u8, data: &[u8]) {
        if let Some(trace) = &mut self.inspection { trace.event("clipboard write".into()); }
        self.term.clipboard_store(clipboard, data);
    }

    fn clipboard_load(&mut self, clipboard: u8, terminator: &str) {
        if let Some(trace) = &mut self.inspection { trace.event("clipboard read".into()); }
        if matches!(clipboard, b'c' | b'p' | b's') && !self.listener.replaying.load(Ordering::Relaxed) {
            (self.listener.sink)(VtEvent::ClipboardRead { selection: clipboard, bell: terminator == "\x07" });
        }
    }

    fn goto(&mut self, line: i32, col: usize) {
        self.observe_line(true);
        let from = self.term.grid().cursor.point;
        self.term.goto(line, col);
        self.marks.horizontal_jump(self.term, from);
    }

    fn goto_col(&mut self, col: usize) {
        self.before_overwrite();
        let from = self.term.grid().cursor.point;
        self.term.goto_col(col);
        self.marks.horizontal_jump(self.term, from);
    }

    fn move_forward(&mut self, count: usize) {
        let from = self.term.grid().cursor.point;
        self.term.move_forward(count);
        self.marks.horizontal_jump(self.term, from);
    }
    fn move_backward_tabs(&mut self, count: u16) {
        self.before_overwrite();
        for _ in 0..count {
            let from = self.term.grid().cursor.point.column;
            if from.0 == 0 { break; }
            self.term.move_backward_tabs(1);
            if self.term.grid().cursor.point.column == from {
                self.term.goto_col(0);
                break;
            }
        }
    }

    fn backspace(&mut self) {
        self.before_overwrite();
        self.term.backspace();
        self.marks.backspaced(self.term);
    }

    fn erase_chars(&mut self, count: usize) {
        self.before_overwrite();
        self.term.erase_chars(count);
        self.repair_wide_cells();
        let line = self.term.grid().cursor.point.line;
        self.marks.erase_input_rows(self.term, line, line);
    }

    fn clear_line(&mut self, mode: LineClearMode) {
        self.before_overwrite();
        let line = self.term.grid().cursor.point.line;
        self.marks.erase_input_rows(self.term, line, line);
        let right = matches!(mode, LineClearMode::Right | LineClearMode::All);
        self.term.clear_line(mode);
        if right { self.marks.trim_input(self.term, false); }
    }

    fn delete_chars(&mut self, count: usize) {
        self.before_overwrite();
        let line = self.term.grid().cursor.point.line;
        self.marks.erase_input_rows(self.term, line, line);
        let cursor = self.term.grid().cursor.point;
        self.term.delete_chars(count.min(self.term.columns() - cursor.column.0));
        self.repair_wide_cells();
        self.marks.trim_input(self.term, false);
    }
    fn move_backward(&mut self, count: usize) { self.before_overwrite(); self.term.move_backward(count); }
    fn insert_blank(&mut self, count: usize) { self.before_overwrite(); self.term.insert_blank(count); self.repair_wide_cells(); }
    fn goto_line(&mut self, line: i32) { self.observe_line(true); self.term.goto_line(line); }
    fn move_up(&mut self, count: usize) { self.observe_line(true); self.term.move_up(count); }
    fn move_down(&mut self, count: usize) { self.observe_line(true); self.term.move_down(count); }
    fn move_up_and_cr(&mut self, count: usize) { self.observe_line(true); self.term.move_up_and_cr(count); }
    fn move_down_and_cr(&mut self, count: usize) { self.observe_line(true); self.term.move_down_and_cr(count); }
    fn restore_cursor_position(&mut self) { self.observe_line(true); self.term.restore_cursor_position(); }

    forward! {
        set_cursor_style(style: Option<CursorStyle>);
        set_cursor_shape(shape: CursorShape);


        device_status(status: usize);

        substitute();
        set_horizontal_tabstop();
        move_forward_tabs(count: u16);
        save_cursor_position();
        clear_tabs(mode: TabulationClearMode);
        set_tabs(interval: u16);
        terminal_attribute(attr: Attr);
        report_mode(mode: Mode);
        set_keypad_application_mode();
        unset_keypad_application_mode();
        set_active_charset(index: CharsetIndex);
        configure_charset(index: CharsetIndex, charset: StandardCharset);
        dynamic_color_sequence(prefix: String, index: usize, terminator: &str);
        push_title();
        pop_title();
        text_area_size_chars();
        set_hyperlink(link: Option<Hyperlink>);
        set_mouse_cursor_icon(icon: CursorIcon);
        report_keyboard_mode();
        set_modify_other_keys(mode: ModifyOtherKeys);
        report_modify_other_keys();
        set_scp(path: ScpCharPath, update: ScpUpdateMode);
    }
}
