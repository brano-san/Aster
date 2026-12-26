use crate::command_marks::{CommandEvent, Marks};
use crate::osc::CommandMark;
use crate::{Line, Listener, TermMode, VtEvent};
use alacritty_terminal::grid::{BidirectionalIterator, Dimensions, GridCell, Scroll};
use alacritty_terminal::index::{Column, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::vte::ansi::*;
use alacritty_terminal::vte::ansi::cursor_icon::CursorIcon;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::Ordering;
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
    pub(crate) view: usize,
    pub(crate) repeat: usize,
    pub(crate) skip: usize,
    pub(crate) cycle: Option<crate::repeat_cycle::RepeatCycle>,
    pub(crate) rewind: &'a mut crate::rewind::Ring,
    pub(crate) marks: &'a mut Marks,
    pub(crate) region: &'a mut Range<i32>,
    pub(crate) listener: &'a Listener,
    pub(crate) output_seq: u64,
    pub(crate) keyboard: &'a mut KeyboardStacks,
    pub(crate) announcements: Option<&'a mut VecDeque<char>>,
    pub(crate) protected: Option<&'a crate::protected_output::ProtectedOutput>,
    pub(crate) matched: Option<&'a mut crate::matched_lines::Monitor>,
    pub(crate) inspection: Option<&'a mut crate::inspection::Inspection>,
}

#[cfg(test)]
std::thread_local!(pub(crate) static INPUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

pub(crate) fn repeat_limit(columns: usize, rows: usize) -> usize { (columns * (rows + 3)).max(64) }

#[derive(Default)]
pub(crate) struct KeyboardStacks([VecDeque<KeyboardModes>; 2]);

impl HandlerWithMarks<'_> {
    fn relative_row(&mut self, delta: i32, column: usize) {
        let line = self.term.grid().cursor.point.line.0 + delta;
        let row = if self.term.mode().contains(TermMode::ORIGIN) {
            if self.region.start >= self.region.end { return; }
            line.clamp(self.region.start, self.region.end - 1) - self.region.start
        } else { line };
        self.term.goto(row, column);
    }

    fn erased_cells(&mut self, mut range: Range<usize>) {
        if range.is_empty() { return; }
        let bg = self.term.grid().cursor.template.bg;
        let line = self.term.grid().cursor.point.line;
        let columns = self.term.columns();
        let row = &mut self.term.grid_mut()[line];
        if range.start > 0 && row[Column(range.start - 1)].flags.contains(crate::Flags::WIDE_CHAR) {
            row[Column(range.start - 1)] = bg.into();
            range.start -= 1;
        }
        if range.end < columns && row[Column(range.end)].flags.contains(crate::Flags::WIDE_CHAR_SPACER) {
            row[Column(range.end)] = bg.into();
            range.end += 1;
        }
        let alt = self.term.mode().contains(TermMode::ALT_SCREEN);
        if self.graphics.placed(alt) { self.graphics.overwrite(alt, line.0, range.start, range.len()); }
    }

    fn release_edge(&mut self, c: char) {
        let cursor = &self.term.grid().cursor;
        let edge = self.term.columns().saturating_sub(c.width().unwrap_or(0));
        let (point, wraps) = (cursor.point, cursor.input_needs_wrap);
        if !wraps && point.column.0 < edge && edge < self.term.columns() { self.term.grid_mut()[point.line][Column(edge)].flags.remove(crate::Flags::WIDE_CHAR_SPACER); }
    }

    fn shifted_cells(&mut self) {
        let line = self.term.grid().cursor.point.line;
        crate::command_marks::normalize_row(&mut self.term.grid_mut()[line]);
    }

    fn redundant_repeats(&self, c: char, count: usize) -> usize {
        let columns = self.term.columns();
        let row = columns / c.width().unwrap_or(0).max(1);
        count.saturating_sub(repeat_limit(columns, self.term.screen_lines())) / row * row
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
        if scrolls { self.before_scroll_up(self.region.start, 1); }
        self.marks.printed_input(self.term, c);
        if !c.is_ascii() && c.width() == Some(0) {
            let at = crate::graphemes::Clusters::previous(self.term).unwrap_or(self.term.grid().cursor.point);
            self.clusters.combine(&mut self.term.grid_mut()[at],c);
        } else {
            let inserts = self.term.mode().contains(TermMode::INSERT);
            if inserts { self.release_edge(c); }
            self.term.input(c);
            if inserts { self.shifted_cells(); }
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

    fn tracking(&self) -> bool {
        self.marks.positions_present() && !self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    fn before_scroll_up(&mut self, from: i32, rows: usize) {
        self.view = self.term.grid().display_offset();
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
        if from != 0 && delta < 0 {
            let moved = self.term.grid().display_offset() - self.view;
            if moved != 0 { self.term.grid_mut().scroll_display(Scroll::Delta(-(moved as i32))); }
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
            self.graphics.erase_rows(self.term.mode().contains(TermMode::ALT_SCREEN), self.region.clone(), self.term.columns());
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
        if let Some(trace) = &mut self.inspection { trace.event(format!("title {}", crate::inspection::preview(title.as_deref().unwrap_or_default(), self.protected))); }
        let title = match self.protected.filter(|_| self.private) {
            Some(filter) => title.map(|s| filter.clean_title(&s)),
            None => title,
        };
        self.term.set_title(title);
    }

    fn input(&mut self, c: char) {
        use crate::graphemes::{Clusters, Input};
        if self.repeat != 0 {
            let count = std::mem::take(&mut self.repeat);
            if self.clusters.enabled() && crate::graphemes::joins(c) {
                let clusters = if c.width() == Some(0) { 1 } else { self.term.columns() / 2 };
                self.cycle = Some(crate::repeat_cycle::RepeatCycle::new(clusters * crate::graphemes::LIMIT, count));
            } else { self.skip = self.redundant_repeats(c, count); }
        }
        if self.skip == 0 {
            if let Some(cycle) = &mut self.cycle {
                let alt = self.term.mode().contains(TermMode::ALT_SCREEN);
                self.skip = cycle.redundant(self.term, self.clusters, || self.graphics.on_screen(alt));
            }
        }
        if self.skip != 0 {
            self.skip -= 1;
            return;
        }
        #[cfg(test)]
        INPUTS.set(INPUTS.get() + 1);
        match self.clusters.input(self.term, c) {
            Input::Discard => {}
            Input::Extend(point, width) => {
                let old = &self.term.grid()[point];
                let wide = old.flags.contains(crate::Flags::WIDE_CHAR);
                let blocked = width == 2 && point.column == self.term.last_column() && !self.term.mode().contains(TermMode::LINE_WRAP);
                if wide == (width == 2) || blocked {
                    let cell = &mut self.term.grid_mut()[point];
                    self.clusters.combine(cell,c);
                    if self.private { cell.flags.insert(crate::protected_output::PRIVATE); }
                } else {
                    let mut cell = old.clone();
                    cell.push_zerowidth(c);
                    cell.flags.set(crate::Flags::WIDE_CHAR, width == 2);
                    if self.private { cell.flags.insert(crate::protected_output::PRIVATE); }
                    if self.term.mode().contains(TermMode::INSERT) && point.column < self.term.last_column() {
                        let next = Point::new(point.line, point.column + 1);
                        if width == 2 {
                            self.input_cell(' ');
                            let spacer = &mut self.term.grid_mut()[next];
                            spacer.flags.insert(crate::Flags::WIDE_CHAR_SPACER);
                            if cell.flags.contains(crate::protected_output::PRIVATE) { spacer.flags.insert(crate::protected_output::PRIVATE); }
                        } else {
                            self.term.grid_mut().cursor.point = next;
                            self.term.grid_mut().cursor.input_needs_wrap = false;
                            self.term.delete_chars(1);
                            self.shifted_cells();
                        }
                        self.term.grid_mut()[point] = cell;
                        return;
                    }
                    self.term.grid_mut().cursor.point = point;
                    self.term.grid_mut().cursor.input_needs_wrap = false;
                    self.input_cell(if width == 2 { '\u{3000}' } else { ' ' });
                    if let Some(start) = Clusters::previous(self.term) {
                        if width == 2 && (start.column == self.term.last_column()
                            || !self.term.grid()[start].flags.contains(crate::Flags::WIDE_CHAR)
                            || !self.term.grid()[start.line][start.column + 1].flags.contains(crate::Flags::WIDE_CHAR_SPACER)) { return; }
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
        if scrolls { self.before_scroll_up(self.region.start, 1); }
        self.term.put_tab(count);
        if scrolls { self.shift(self.region.start, -1); }
    }

    fn linefeed(&mut self) {
        self.progress.clear_detected();
        let scrolls = self.at_scroll_bottom();
        self.observe_line(true);
        if scrolls { self.before_scroll_up(self.region.start, 1); }
        self.term.linefeed();
        if scrolls { self.shift(self.region.start, -1); }
    }

    fn newline(&mut self) {
        self.progress.clear_detected();
        let scrolls = self.at_scroll_bottom();
        self.observe_line(true);
        if scrolls { self.before_scroll_up(self.region.start, 1); }
        self.term.newline();
        if scrolls { self.shift(self.region.start, -1); }
    }

    fn scroll_up(&mut self, count: usize) {
        self.observe_line(true);
        let count = count.min((self.region.end - self.region.start) as usize);
        self.before_scroll_up(self.region.start, count);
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
        if self.region.contains(&from) { self.before_scroll_up(from, count.min((self.region.end - from) as usize)); }
        self.term.delete_lines(count);
        if self.region.contains(&from) {
            self.shift(from, -(count.min((self.region.end - from) as usize) as i32));
        }
    }

    fn clear_screen(&mut self, mode: ClearMode) {
        self.observe_line(true);
        let alt = self.term.mode().contains(TermMode::ALT_SCREEN);
        if matches!(mode, ClearMode::All) { self.graphics.clear(alt); }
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
        let clears_history = matches!(mode, ClearMode::Saved) && !alt;
        self.history_coordinates.1 += i64::from(scrolled.max(0));
        if clears_history { self.history_coordinates.0 = self.history_coordinates.0.wrapping_add(1); }
        self.before_scroll_up(0, scrolled.max(0) as usize);
        if clears_history {
            self.archive.clear();
            self.graphics.retain_history(0);
        }
        let below = matches!(mode, ClearMode::Below);
        let line = self.term.grid().cursor.point.line;
        match mode {
            ClearMode::Below => self.marks.erase_input_rows(self.term, line, self.term.bottommost_line()),
            ClearMode::Above => self.marks.erase_input_rows(self.term, Line(0), line),
            ClearMode::All => self.marks.erase_input_rows(self.term, Line(0), self.term.bottommost_line()),
            ClearMode::Saved => {}
        }
        let column = self.term.grid().cursor.point.column.0;
        let erased = match mode {
            ClearMode::Below => {
                self.graphics.erase_rows(alt, line.0 + 1..rows, self.term.columns());
                column..self.term.columns()
            }
            ClearMode::Above => {
                self.graphics.erase_rows(alt, 0..line.0, self.term.columns());
                0..column + 1
            }
            _ => 0..0,
        };
        let reset_first = matches!(mode, ClearMode::Above) && line == Line(1);
        self.term.clear_screen(mode);
        if reset_first { self.term.grid_mut().reset_region(..line); }
        self.erased_cells(erased);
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
        self.progress.full_reset();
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

    fn decaln(&mut self) {
        self.before_overwrite();
        self.term.decaln();
        self.graphics.erase_rows(self.term.mode().contains(TermMode::ALT_SCREEN), 0..self.term.screen_lines() as i32, self.term.columns());
    }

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
            self.clusters.last = None;
            self.progress.clear_detected();
            if let Some(search) = &mut self.search { search.reset_index(); }
            if let Some(monitor) = &mut self.matched { monitor.screen_changed(); }
        }
        self.column_mode(mode);
    }

    fn unset_private_mode(&mut self, mode: PrivateMode) {
        self.before_overwrite();
        if mode == PrivateMode::Named(NamedPrivateMode::SyncUpdate) { self.progress.held_text_ended(); }
        if mode == PrivateMode::Unknown(2027) { self.clusters.set(false); return; }
        if mode == PrivateMode::Unknown(2031) { self.listener.colors.write().unwrap().subscribed = false; return; }
        let old_alt = self.term.mode().contains(TermMode::ALT_SCREEN);
        if let Some(trace) = &mut self.inspection { trace.event(format!("reset {mode:?}")); }
        self.term.unset_private_mode(mode);
        if old_alt && !self.term.mode().contains(TermMode::ALT_SCREEN) {
            self.history_coordinates.0 = self.history_coordinates.0.wrapping_add(1);
            if let Some(search) = &mut self.search { search.reset_index(); }
            self.clusters.last = None;
            self.graphics.clear(true);
            self.graphics.drop_earlier_upload();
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
        self.relative_row(0, col);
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
            self.term.grid_mut().cursor.input_needs_wrap = false;
            if self.term.grid().cursor.point.column == from {
                self.relative_row(0, 0);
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
        let start = self.term.grid().cursor.point.column.0;
        self.term.erase_chars(count);
        self.erased_cells(start..(start + count).min(self.term.columns()));
        let line = self.term.grid().cursor.point.line;
        self.marks.erase_input_rows(self.term, line, line);
    }

    fn clear_line(&mut self, mode: LineClearMode) {
        let cursor = &self.term.grid().cursor;
        let erased = match mode {
            LineClearMode::Right if cursor.input_needs_wrap => return,
            LineClearMode::Right => cursor.point.column.0..self.term.columns(),
            LineClearMode::Left => 0..cursor.point.column.0 + 1,
            LineClearMode::All => 0..self.term.columns(),
        };
        self.before_overwrite();
        let line = self.term.grid().cursor.point.line;
        self.marks.erase_input_rows(self.term, line, line);
        let right = matches!(mode, LineClearMode::Right | LineClearMode::All);
        self.term.clear_line(mode);
        self.erased_cells(erased);
        if right { self.marks.trim_input(self.term, false); }
    }

    fn delete_chars(&mut self, count: usize) {
        self.before_overwrite();
        let line = self.term.grid().cursor.point.line;
        self.marks.erase_input_rows(self.term, line, line);
        let cursor = self.term.grid().cursor.point;
        self.term.delete_chars(count.min(self.term.columns() - cursor.column.0));
        self.shifted_cells();
        self.marks.trim_input(self.term, false);
    }
    fn move_backward(&mut self, count: usize) { self.before_overwrite(); self.term.move_backward(count); }
    fn insert_blank(&mut self, count: usize) { self.before_overwrite(); self.term.insert_blank(count); self.shifted_cells(); }
    fn goto_line(&mut self, line: i32) { self.observe_line(true); self.term.goto_line(line); }
    fn move_up(&mut self, count: usize) { self.observe_line(true); self.relative_row(-(count as i32), self.term.grid().cursor.point.column.0); }
    fn move_down(&mut self, count: usize) { self.observe_line(true); self.relative_row(count as i32, self.term.grid().cursor.point.column.0); }
    fn move_up_and_cr(&mut self, count: usize) { self.observe_line(true); self.relative_row(-(count as i32), 0); }
    fn move_down_and_cr(&mut self, count: usize) { self.observe_line(true); self.relative_row(count as i32, 0); }
    fn restore_cursor_position(&mut self) {
        self.observe_line(true);
        let columns = self.term.columns();
        crate::command_marks::settle_wrap(&mut self.term.grid_mut().saved_cursor, columns);
        self.term.restore_cursor_position();
    }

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
