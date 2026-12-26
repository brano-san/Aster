use crate::osc::CommandMark;
use crate::{Cell, Column, Flags, Line, Listener, Point, Scroll, SelectionType, Side, Size, TermMode, Terminal};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::grid::{Cursor, Grid, Row};
use alacritty_terminal::selection::Selection;
use alacritty_terminal::term::cell::{CellExtra, LineLength};
use alacritty_terminal::term::Term;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;
use std::ops::Range;
use std::sync::Arc;

#[path = "command_blocks.rs"]
mod blocks;
#[path = "prompt_cursor.rs"]
mod prompt_cursor;
pub use blocks::{CommandBlock, StickyCommand};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
struct Position {
    row: i64,
    column: usize,
}

const COMMANDS_PER_POSITION: usize = 16;
const COMMAND_CHARS: usize = 480;
const CAPTURE_CHARS: usize = 16384;
const COMMAND_BYTES: usize = 16 * 1024 * 1024;
const PREVIEW_CHARS: usize = 120;
const PREVIEW_ROWS: i32 = 8;
pub(crate) const IMAGE_MATCHES: u64 = 1 << 63;

pub(crate) enum CommandEvent {
    Started,
    Finished(Option<i32>, Option<Box<CompletedCommand>>),
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandSummary {
    pub id: u64,
    pub command: String,
    pub preview: String,
    pub status: Option<i32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CommandTiming {
    pub started: u64,
    pub duration_ms: u64,
    pub cwd: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompletedCommand {
    pub text: String,
    pub exit: Option<i32>,
    #[serde(flatten)]
    pub timing: CommandTiming,
}

struct MarkedCommand<'a> {
    id: u64,
    input: Option<Position>,
    output: Range<Position>,
    text: &'a str,
}

struct Pending {
    oversized: bool,
    timing: CommandTiming,
    clock: Option<std::time::Instant>,
    input: Option<Position>,
    output: Option<Position>,
    command: String,
    saved_id: Option<u64>,
}

struct Command {
    timing: CommandTiming,
    input: Option<Position>,
    range: Range<Position>,
    command: String,
    preview: String,
    status: Option<i32>,
}


struct TailSelection<C> {
    visible: std::ops::RangeInclusive<i64>,
    prompts: Vec<Position>,
    commands: Vec<(u64,C)>,
}

impl<C: std::borrow::Borrow<Command>> TailSelection<C> {
    fn markers(mut self, clean: impl Fn(&str) -> std::borrow::Cow<'_,str>) -> Vec<(Position,String)> {
        let visible = self.visible;
        let mut markers: Vec<_> = self.prompts.into_iter().map(|p| (p, "\x1b]133;A\x07".to_owned())).collect();
        self.commands.sort_unstable_by_key(|&(id,_)| id);
        for (id,command) in self.commands {
            let command = command.borrow();
            if let Some(input) = command.input.filter(|p| visible.contains(&p.row)) {
                markers.push((input, "\x1b]133;B\x07".to_owned()));
            }
            let mut start = format!("\x1b]133;C;aster={id},");
            let label = clean(&command.command);
            let label = if label.chars().count() <= COMMAND_CHARS { label.as_ref() } else { "" };
            for ch in label.chars() {
                for byte in ch.encode_utf8(&mut [0; 4]).bytes() { write!(start, "{byte:02x}").unwrap(); }
            }
            if command.timing.started != 0 {
                write!(start, ";time={},{}", command.timing.started, command.timing.duration_ms).unwrap();
                if let Some(dir) = command.timing.cwd.as_deref().map(&clean).filter(|dir| start.len() + dir.len().saturating_mul(2) + 1 < 4096) {
                    start.push(',');
                    for byte in dir.bytes() { write!(start, "{byte:02x}").unwrap(); }
                }
            }
            start.push('\x07');
            let status = command.status.map_or_else(String::new, |status| format!(";{status}"));
            let end = format!("\x1b]133;D{status}\x07");
            markers.extend([(command.range.start, start), (command.range.end, end)]);
        }
        markers.sort_by_key(|(p, _)| *p);
        markers
    }
}

struct TailRow {
    width: usize,
    offsets: Vec<usize>,
    text: String,
    wrapped: bool,
}

impl TailRow {
    fn offset(&self, column: usize) -> usize {
        self.offsets.get(column.min(self.width)).copied().unwrap_or(column.min(self.width))
    }
}

#[derive(Default)]
pub struct SavedTail {
    plain: Vec<String>,
    rows: Vec<TailRow>,
    selection: Option<TailSelection<Command>>,
}

impl SavedTail {
    pub fn serialize(self, clean: impl Fn(&str) -> std::borrow::Cow<'_,str>) -> Vec<String> {
        let Some(selection) = self.selection else { return self.plain };
        let first = *selection.visible.start();
        let mut markers = selection.markers(clean).into_iter().peekable();
        let mut lines = Vec::new();
        let mut logical = String::new();
        for (i,row) in self.rows.into_iter().enumerate() {
            let mut col = 0;
            while let Some((pos,marker)) = markers.next_if(|(p,_)| p.row == first+i as i64) {
                logical.push_str(&row.text[row.offset(col)..row.offset(pos.column)]);
                logical.extend(std::iter::repeat_n(' ',pos.column.saturating_sub(row.width.max(col))));
                logical.push_str(&marker);
                col = pos.column;
            }
            logical.push_str(&row.text[row.offset(col)..]);
            if !row.wrapped { lines.push(std::mem::take(&mut logical)); }
        }
        if !logical.is_empty() { lines.push(logical); }
        lines
    }
}

impl Command {
    fn bytes(&self) -> usize {
        self.command.capacity() + self.preview.capacity() + self.timing.cwd.as_ref().map_or(0, String::capacity)
    }
}

#[derive(Default)]
pub(crate) struct Marks {
    #[cfg(test)]
    pub(crate) command_visits: usize,
    #[cfg(test)]
    pub(crate) anchor_visits: usize,
    #[cfg(test)]
    pub(crate) reflow_visits: usize,
    command_bytes: usize,
    pub(crate) prompt_serial: u64,
    base: i64,
    pub(crate) record_commands: bool,
    matches: BTreeMap<u64, Position>,
    match_rows: BTreeSet<(i64,u64)>,
    pem: BTreeMap<i64, bool>,
    prompts: BTreeSet<Position>,
    navigation: Option<Position>,
    input: Option<Position>,
    pub(crate) prompt_open: bool,
    redraw_prompt: Option<Position>,
    input_end: Option<Position>,
    right_prompt: Option<Position>,
    overwritten_space: Option<Position>,
    erased_input_rows: BTreeSet<i64>,
    running: Option<Pending>,
    commands: BTreeMap<u64, Command>,
    commands_by_start: BTreeSet<(Position, u64)>,
    commands_by_end: BTreeSet<(i64, u64)>,
    commands_by_input: BTreeSet<(i64, u64)>,
    failures: BTreeSet<(Position, u64)>,
    failure_rows: Option<(i64,crate::search::Ruler)>,
    last_id: u64,
    alt_saved_cursor: Option<Cursor<Cell>>,
    pub(crate) integrated: bool,
}

impl Marks {
    pub(crate) fn anchor_match(&mut self, id: u64, row: i32) {
        let row = self.base + i64::from(row);
        self.set_match(id,Position { row, column: 0 });
    }

    fn set_match(&mut self, id: u64, p: Position) {
        if let Some(old) = self.matches.insert(id,p) { self.match_rows.remove(&(old.row,id)); }
        self.match_rows.insert((p.row,id));
    }

    fn remap_matches(&mut self, rows: Range<i64>, mut position: impl FnMut(Position) -> Option<Position>) {
        let ids: Vec<_> = self.match_rows.range((rows.start,0)..(rows.end,0)).map(|&(_,id)| id).collect();
        #[cfg(test)]
        { self.anchor_visits += ids.len(); }
        for id in ids {
            if let Some(next) = position(self.matches[&id]) { self.set_match(id,next); }
            else { self.remove_match(id); }
        }
    }

    pub(crate) fn remove_match(&mut self, id: u64) {
        if let Some(old) = self.matches.remove(&id) { self.match_rows.remove(&(old.row,id)); }
    }

    pub(crate) fn match_row(&self, id: u64) -> Option<i32> { i32::try_from(self.matches.get(&id)?.row - self.base).ok() }
    pub(crate) fn new_session(&mut self) -> Self {
        let mut previous = std::mem::take(self);
        previous.integrated = false;
        previous.running = None;
        previous.input = None;
        previous.prompt_open = false;
        previous.redraw_prompt = None;
        previous.input_end = None;
        previous.navigation = None;
        previous.alt_saved_cursor = None;
        previous
    }

    pub(crate) fn reset(&mut self) {
        *self = Self { last_id: self.last_id, record_commands: self.record_commands, ..Self::default() };
    }

    pub(crate) fn event(&mut self, term: &Term<Listener>, mark: CommandMark, cwd: Option<&str>, protected: Option<&crate::protected_output::ProtectedOutput>) -> Option<CommandEvent> {
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return None;
        }
        let cursor = &term.grid().cursor;
        let position = Position {
            row: self.base + i64::from(cursor.point.line.0),
            column: cursor.point.column.0 + usize::from(cursor.input_needs_wrap),
        };
        self.overwritten_space = None;
        self.integrated = true;
        match mark {
            CommandMark::Prompt { redraw } => {
                self.prompt_open = true;
                self.redraw_prompt = redraw.then_some(position);
                self.right_prompt = None;
                self.erased_input_rows.clear();
                self.input_end = None;
                self.prompt_serial = self.prompt_serial.wrapping_add(1);
                self.prompts.insert(position);
                self.limit_prompts(term.history_size(),term.screen_lines(),Some(position));
                self.input = None;
                if self.running.as_ref().is_none_or(|running| running.saved_id.is_none()) {
                    self.running = None;
                }
            }
            CommandMark::Input => {
                self.input = Some(position);
                self.input_end = self.prompt_open.then_some(position);
            }
            CommandMark::Output(saved) if self.running.is_none() => {
                self.prompt_open = false;
                self.input_end = None;
                let input = self.input.take();
                let mut oversized = false;
                let (saved_id, command, timing, clock) = if let Some((id, command, timing)) = saved {
                    (Some(id), command, timing, None)
                } else {
                    let command = input.filter(|start| *start < position)
                        .and_then(|start| self.bounds(term, &(start..position)))
                        .map_or_else(String::new, |(start, end)| {
                            let text = range_text(term, start, end, CAPTURE_CHARS + 1);
                            oversized = text.chars().count() > CAPTURE_CHARS;
                            if oversized { String::new() } else { text.trim().to_owned() }
                        });
                    let command = if let Some(filter) = protected { filter.clean_text(&command) } else { command };
                    let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
                    (None, command, CommandTiming { started, duration_ms: 0, cwd: cwd.map(str::to_owned) }, Some(std::time::Instant::now()))
                };
                self.running = Some(Pending { oversized, timing, clock, input: input.filter(|p| *p <= position), output: Some(position), command, saved_id });
                return Some(CommandEvent::Started);
            }
            CommandMark::Done(status) => {
                self.prompt_open = false;
                self.input_end = None;
                let mut running = self.running.take()?;
                if let Some(clock) = running.clock { running.timing.duration_ms = clock.elapsed().as_millis().min(u128::from(u64::MAX)) as u64; }
                let record = (self.record_commands && running.clock.is_some() && !running.command.is_empty()).then(|| Box::new(CompletedCommand {
                    text: running.command.clone(), exit: status, timing: running.timing.clone(),
                }));
                let Some(id) = running.saved_id.filter(|&id| id > self.last_id)
                    .or_else(|| self.last_id.checked_add(1)) else { return Some(CommandEvent::Finished(status, record)) };
                self.last_id = id;
                if let Some(start) = running.output.filter(|start| *start <= position) {
                    let range = start..position;
                    let preview = self.bounds(term, &range).map_or_else(String::new, |(first, last)| {
                        let end = last.min(Point::new(first.line + PREVIEW_ROWS, Column(0)));
                        let output = range_text(term, first, end, PREVIEW_CHARS);
                        output.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default().to_owned()
                    });
                    let command = Command { timing: running.timing, input: running.input, command: running.command, preview, status, range };
                    self.insert_command(id,command);
                    let mut at_start = self.commands_by_start.range((start, 0)..=(start, u64::MAX));
                    let first = at_start.next().copied().filter(|_| at_start.nth(COMMANDS_PER_POSITION - 1).is_some());
                    if let Some(first) = first {
                        self.remove_command(first.1);
                    }
                    self.limit_commands(term.history_size(), term.screen_lines());
                }
                return Some(CommandEvent::Finished(status, record));
            }
            CommandMark::Output(_) => {}
        }
        None
    }

    fn insert_command(&mut self, id: u64, command: Command) {
        self.command_bytes += command.bytes();
        self.commands_by_start.insert((command.range.start,id));
        self.commands_by_end.insert((command.range.end.row,id));
        if let Some(p) = command.input { self.commands_by_input.insert((p.row,id)); }
        if command.status.is_some_and(|code| code != 0) { self.failures.insert((command.range.start,id)); self.failure_rows = None; }
        self.commands.insert(id,command);
    }

    fn remove_command(&mut self, id: u64) -> Option<Command> {
        let command = self.commands.remove(&id)?;
        self.command_bytes -= command.bytes();
        self.commands_by_start.remove(&(command.range.start,id));
        self.commands_by_end.remove(&(command.range.end.row,id));
        if let Some(p) = command.input { self.commands_by_input.remove(&(p.row,id)); }
        if self.failures.remove(&(command.range.start,id)) { self.failure_rows = None; }
        Some(command)
    }

    fn limit_prompts(&mut self, history: usize, rows: usize, current: Option<Position>) {
        let limit = history.saturating_add(rows).max(COMMANDS_PER_POSITION);
        if self.prompts.len() <= limit.saturating_mul(3) { return; }
        let mut keep: BTreeSet<_> = self.prompts.iter().rev().take(limit).copied().collect();
        let inputs = self.commands.values().map(|c| c.input.unwrap_or(c.range.start))
            .chain(self.running.as_ref().and_then(|c| c.input.or(c.output))).chain(self.input).chain(current);
        for at in inputs {
            if let Some(&prompt) = self.prompts.range(..=at).next_back() { keep.insert(prompt); }
        }
        self.prompts = keep;
    }

    fn limit_commands(&mut self, history: usize, rows: usize) {
        let limit = history.saturating_add(rows).max(COMMANDS_PER_POSITION);
        while self.commands.len() > limit || self.command_bytes > COMMAND_BYTES {
            self.remove_command(*self.commands.first_key_value().unwrap().0);
        }
        self.limit_prompts(history,rows,None);
    }

    fn remap(&mut self, rows: Range<i64>, mut position: impl FnMut(Position) -> Option<Position>) {
        if rows.is_empty() { return; }
        let first = Position { row: rows.start, column: 0 };
        let last = Position { row: rows.end, column: 0 };
        let pem: Vec<_> = self.pem.range(rows.clone()).map(|(&row,&state)| (row,state)).collect();
        for &(row,_) in &pem { self.pem.remove(&row); }
        for (row,state) in pem {
            if let Some(p) = position(Position { row, column: 0 }).filter(|p| p.column == 0 && p.row <= self.base) {
                self.pem.insert(p.row,state);
            }
        }
        let prompts: Vec<_> = self.prompts.range(first..last).copied().collect();
        for p in &prompts { self.prompts.remove(p); }
        self.prompts.extend(prompts.into_iter().filter_map(&mut position));
        self.remap_matches(rows.clone(),&mut position);
        self.navigation = self.navigation.and_then(&mut position);
        self.input = self.input.and_then(&mut position);
        self.redraw_prompt = self.redraw_prompt.and_then(&mut position);
        self.input_end = self.input_end.and_then(&mut position);
        self.right_prompt = self.right_prompt.and_then(&mut position);
        self.overwritten_space = self.overwritten_space.and_then(&mut position);
        self.erased_input_rows = std::mem::take(&mut self.erased_input_rows).into_iter().filter_map(|row| position(Position { row, column: 0 }).map(|p| p.row)).collect();
        if let Some(running) = self.running.as_mut() {
            running.input = running.input.and_then(&mut position);
            running.output = running.output.and_then(&mut position);
        }
        let range = (rows.start,0)..(rows.end,0);
        let mut affected: Vec<_> = self.commands_by_end.range(range.clone()).map(|&(_,id)| id)
            .chain(self.commands_by_start.range((first,0)..(last,0)).map(|&(_,id)| id))
            .chain(self.commands_by_input.range(range).map(|&(_,id)| id)).collect();
        affected.sort_unstable();
        affected.dedup();
        #[cfg(test)]
        { self.command_visits += affected.len(); }
        for id in affected {
            let mut command = self.remove_command(id).unwrap();
            let Some(start) = position(command.range.start) else { continue };
            let Some(end) = position(command.range.end) else { continue };
            if start > end { continue; }
            command.input = command.input.and_then(&mut position).filter(|p| *p <= start);
            command.range = start..end;
            self.insert_command(id,command);
        }
    }

    pub(crate) fn retain_history(&mut self, history: usize, rows: usize) {
        let oldest = self.base - history as i64;
        if history == 0 { self.pem.clear(); }
        while self.pem.first_key_value().is_some_and(|(&row, _)| row < oldest) { self.pem.pop_first(); }
        while let Some(&(row,id)) = self.match_rows.first() {
            if row >= oldest { break; }
            self.remove_match(id);
        }
        while self.prompts.first().is_some_and(|p| p.row < oldest) {
            self.prompts.pop_first();
        }
        self.navigation = self.navigation.filter(|p| p.row >= oldest);
        self.input = self.input.filter(|p| p.row >= oldest);
        self.redraw_prompt = self.redraw_prompt.filter(|p| p.row >= oldest);
        if let Some(running) = self.running.as_mut() {
            running.input = running.input.filter(|p| p.row >= oldest);
            running.output = running.output.filter(|p| p.row >= oldest);
        }
        while let Some(&(_,id)) = self.commands_by_start.first().filter(|(start,_)| start.row < oldest) {
            self.remove_command(id);
        }
        self.limit_commands(history, rows);
    }

    pub(crate) fn shift(&mut self, region: Range<i32>, delta: i32, history: usize, rows: i32) {
        if delta < 0 && region.start == 0 {
            let fixed = self.base + i64::from(region.end);
            self.base -= i64::from(delta);
            if region.end < rows {
                self.remap(fixed..i64::MAX, |mut p| {
                    if p.row >= fixed {
                        p.row -= i64::from(delta);
                    }
                    Some(p)
                });
            }
            self.retain_history(history, rows as usize);
        } else if delta != 0 {
            let from = self.base + i64::from(region.start);
            let to = self.base + i64::from(region.end);
            self.remap(from..to, |mut p| {
                if (from..to).contains(&p.row) {
                    p.row += i64::from(delta);
                    if !(from..to).contains(&p.row) { return None; }
                }
                Some(p)
            });
        }
    }

    pub(crate) fn positions_present(&self) -> bool {
        !self.pem.is_empty() || !self.matches.is_empty() || !self.prompts.is_empty() || self.input.is_some() || self.running.as_ref().is_some_and(|running| running.output.is_some())
            || !self.commands.is_empty()
    }

    pub(crate) fn stop_navigation(&mut self) {
        self.navigation = None;
    }

    pub(crate) fn leave_alt(&mut self, term: &mut Term<Listener>) {
        if let Some(saved_cursor) = self.alt_saved_cursor.take() {
            term.grid_mut().saved_cursor = saved_cursor;
        }
        self.retain_history(term.history_size(), term.screen_lines());
    }

    pub(crate) fn resize(&mut self, term: &mut Term<Listener>, size: Size, preserve_selection: bool) {
        if size.rows > term.screen_lines() && size.cols != term.columns() {
            self.resize(term, Size::new(size.cols, term.screen_lines()), preserve_selection);
        }
        let selection = if preserve_selection && size.cols != term.columns() {
            term.selection.as_ref().and_then(|selection| crate::selected_range(selection, term)).map(|range| {
                let position = |point: Point| Position { row: self.base + i64::from(point.line.0), column: point.column.0 };
                [position(range.start), position(range.end)]
            })
        } else {
            None
        };
        let cursor = if size.cols != term.columns() { self.anchored_cursor(term) } else { None };
        if !self.positions_present() && selection.is_none() && cursor.is_none() {
            resize_below_cursor(term, size);
            return;
        }
        if size.cols == term.columns() {
            let previous = term.grid().cursor.point.line.0;
            resize_below_cursor(term, size);
            self.base += i64::from(previous - term.grid().cursor.point.line.0);
            let bottom = self.base + size.rows as i64;
            let oldest = self.base - term.history_size() as i64;
            self.remap(bottom..i64::MAX, |p| (oldest..bottom).contains(&p.row).then_some(p));
            while self.pem.last_key_value().is_some_and(|(&row,_)| row > self.base) { self.pem.pop_last(); }
            self.retain_history(term.history_size(),size.rows);
        } else {
            self.reflow_marks(term,size,selection,cursor);
        }
    }

    fn anchored_cursor(&self, term: &Term<Listener>) -> Option<Position> {
        let grid = term.grid();
        let Point { line, column } = grid.cursor.point;
        let end = column.0 + usize::from(grid.cursor.input_needs_wrap);
        let position = Position { row: self.base + i64::from(line.0), column: end };
        if end < grid[line].line_length().0 { return Some(position); }
        let mut row = line;
        let mut before = (end + 1).min(term.columns());
        while !grid[row][..Column(before)].iter().any(|cell| cell.flags.contains(Flags::WIDE_CHAR)) {
            row -= 1;
            if row < term.topmost_line() || !grid[row][term.last_column()].flags.contains(Flags::WRAPLINE) { return None; }
            before = term.columns();
        }
        Some(position)
    }

    fn reflow_marks(&mut self, term: &mut Term<Listener>, size: Size, selection: Option<[Position;2]>, cursor: Option<Position>) {
        let mut cells = Vec::new();
        let points = self.prompts.iter().copied().chain(self.matches.values().copied()).chain(self.navigation).chain(self.input).chain(self.input_end).chain(self.right_prompt).chain(self.redraw_prompt)
            .chain(self.pem.keys().map(|&row| Position { row, column: 0 }))
            .chain(self.running.as_ref().and_then(|running| running.output))
            .chain(self.running.as_ref().and_then(|running| running.input))
            .chain(self.commands.values().filter_map(|command| command.input))
            .chain(self.commands.values().flat_map(|command| [command.range.start, command.range.end]))
            .chain(selection.into_iter().flatten()).chain(cursor);
        let grid = term.grid_mut();
        let oldest = -(grid.history_size() as i32);
        let bottom = grid.screen_lines() as i32;
        for p in points {
            let line = Line((p.row - self.base) as i32);
            if !(oldest..bottom).contains(&line.0) { continue; }
            let row = &grid[line];
            let end = row.line_length().0;
            let mut col = p.column.min(end.saturating_sub(1));
            let mut after = p.column.saturating_sub(col);
            let flags = row[Column(col)].flags;
            if flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) && line.0 < grid.screen_lines() as i32 - 1 {
                col = 0;
                after = 0;
                cells.push(((line.0 + 1,col),p,after));
                continue;
            }
            if col > 0 && flags.contains(Flags::WIDE_CHAR_SPACER) {
                col -= 1;
                after += 1;
            }
            cells.push(((line.0,col),p,after));
        }
        cells.sort_unstable_by_key(|item| item.0);
        let mut markers = HashMap::with_capacity(cells.len());
        let mut inner = 0;
        let mut start = 0;
        for group in cells.chunk_by(|a,b| a.0 == b.0) {
            let (line,col) = group[0].0;
            let positions = start..start + group.len();
            start = positions.end;
            let cell = &mut grid[Line(line)][Column(col)];
            let original = cell.extra.clone();
            cell.push_zerowidth('\0');
            let key = cell.extra.as_ref().map(Arc::as_ptr).unwrap();
            let leading = group.iter().any(|(_,p,_)| p.column == 0 && self.pem.contains_key(&p.row));
            inner += usize::from(!leading);
            markers.insert(key, (original, positions, leading));
        }
        let mut anchors = HashMap::with_capacity(cells.len());
        term.resize(size);
        let grid = term.grid_mut();
        let oldest = -(grid.history_size() as i32);
        let rows = grid.screen_lines() as i32;
        for line in (oldest..rows).rev().map(Line) {
            if markers.is_empty() { break; }
            let columns = if inner == 0 { 1 } else { size.cols };
            #[cfg(test)]
            { self.reflow_visits += columns; }
            for col in 0..columns {
                let key = grid[line][Column(col)].extra.as_ref().map(Arc::<CellExtra>::as_ptr);
                let Some((original, positions, leading)) = key.and_then(|key| markers.remove(&key)) else { continue };
                inner -= usize::from(!leading);
                grid[line][Column(col)].extra = original;
                for &(_,old,after) in &cells[positions] {
                    anchors.insert(old, Position { row: self.base + i64::from(line.0), column: (col + after).min(size.cols) });
                    if cursor == Some(old) && line.0 >= 0 && col + after <= size.cols {
                        grid.cursor.input_needs_wrap = col + after == size.cols;
                        grid.cursor.point = Point::new(line, Column((col + after).min(size.cols - 1)));
                    }
                }
            }
        }
        self.remap(i64::MIN..i64::MAX, |p| anchors.get(&p).copied());
        if let Some(cursor) = cursor.and_then(|cursor| anchors.get(&cursor)) {
            let last = anchors.values().map(|p| p.row).max().unwrap_or(self.base);
            self.return_cursor_row(term.grid_mut(), *cursor, last);
        }
        self.limit_commands(term.history_size(), term.screen_lines());
        if let Some((start, end)) = selection.and_then(|[start, end]| {
            let start = *anchors.get(&start)?;
            let end = *anchors.get(&end)?;
            self.bounds(term, &(start..end)).filter(|(start, end)| start <= end && end.column.0 < size.cols)
        }) {
            let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
            selection.update(end, Side::Right);
            term.selection = Some(selection);
        }
    }

    fn return_cursor_row(&mut self, grid: &mut Grid<Cell>, cursor: Position, last: i64) {
        let hidden = self.base - cursor.row;
        let (rows, columns) = (grid.screen_lines(), grid.columns());
        if hidden <= 0 || hidden >= rows as i64 || self.matches.range(IMAGE_MATCHES..).any(|(_, p)| p.row >= self.base) { return; }
        let hidden = hidden as usize;
        let empty = rows - hidden;
        if last >= self.base + empty as i64 || (empty..rows).any(|line| grid[Line(line as i32)].line_length().0 != 0) { return; }
        grid.cursor.point.line = Line(0);
        grid.resize(false, empty, columns);
        grid.resize(false, rows, columns);
        grid.cursor.input_needs_wrap = cursor.column == columns;
        grid.cursor.point = Point::new(Line(0), Column(cursor.column.min(columns - 1)));
        self.base -= hidden as i64;
        self.pem.retain(|&row, _| row <= self.base);
    }

    fn bounds(&self, term: &Term<Listener>, range: &Range<Position>) -> Option<(Point, Point)> {
        let start = Point::new(Line(i32::try_from(range.start.row - self.base).ok()?), Column(range.start.column));
        let end = Point::new(Line(i32::try_from(range.end.row - self.base).ok()?), Column(range.end.column));
        (start.line >= term.topmost_line() && end.line <= term.bottommost_line()
            && start.column.0 <= term.columns() && end.column.0 <= term.columns()).then_some((start, end))
    }
}

fn range_text(term: &Term<Listener>, start: Point, end: Point, mut remaining: usize) -> String {
    let grid = term.grid();
    let mut text = String::new();
    for y in start.line.0..=end.line.0 {
        let row = &grid[Line(y)];
        let from = if y == start.line.0 { start.column.0 } else { 0 };
        let to = if y == end.line.0 { end.column.0 } else { row.line_length().0 };
        for cell in &row[..][from.min(to)..to] {
            if remaining == 0 {
                return text;
            }
            if !cell.flags.intersects(Flags::LEADING_WIDE_CHAR_SPACER | Flags::WIDE_CHAR_SPACER) {
                if crate::protected_output::masked(cell, &mut text) { continue; }
                text.push(cell.c);
                remaining -= 1;
                for combining in cell.zerowidth().into_iter().flatten().take(remaining) {
                    text.push(*combining);
                    remaining -= 1;
                }
            }
        }
        if y != end.line.0 && !row[term.last_column()].flags.contains(Flags::WRAPLINE) && remaining > 0 {
            text.push('\n');
            remaining -= 1;
        }
    }
    text
}

pub(crate) fn normalize_row(row: &mut Row<Cell>) {
    let special = Flags::WIDE_CHAR | Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::WRAPLINE;
    if !row[..].iter().any(|cell| cell.flags.intersects(special)) { return; }
    let last = row.len() - 1;
    for column in 0..=last {
        let flags = row[Column(column)].flags;
        let has = |column: usize, flag| row[Column(column)].flags.contains(flag);
        let broken = flags.contains(Flags::WIDE_CHAR) && (column == last || !has(column + 1, Flags::WIDE_CHAR_SPACER))
            || flags.contains(Flags::WIDE_CHAR_SPACER) && (column == 0 || !has(column - 1, Flags::WIDE_CHAR))
            || flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) && column != last;
        if broken {
            row[Column(column)] = row[Column(column)].bg.into();
        } else if column != last && flags.contains(Flags::WRAPLINE) {
            row[Column(column)].flags.remove(Flags::WRAPLINE);
        }
    }
}

pub(crate) fn normalize_grid(grid: &mut Grid<Cell>) {
    for line in grid.topmost_line().0..=grid.bottommost_line().0 { normalize_row(&mut grid[Line(line)]); }
}

impl Terminal {
    pub(crate) fn with_primary(&mut self, work: impl FnOnce(&mut Self)) {
        if !self.mode().contains(TermMode::ALT_SCREEN) { return work(self); }
        let size = self.size;
        let selection = self.term.selection.take();
        let mut alt = std::mem::replace(self.term.grid_mut(), alacritty_terminal::grid::Grid::new(size.rows, size.cols, 0));
        self.term.swap_alt();
        self.marks.leave_alt(&mut self.term);
        work(self);
        self.marks.alt_saved_cursor = Some(self.term.grid().saved_cursor.clone());
        self.term.swap_alt();
        if self.size != size {
            alt.resize(false, self.size.rows, self.size.cols);
            settle_wrap(&mut alt.cursor, self.size.cols);
            if self.size.cols != size.cols { normalize_grid(&mut alt); }
        } else { self.term.selection = selection; }
        *self.term.grid_mut() = alt;
    }

    pub fn pem_checkpoint(&self, row: i32) -> (i32, Option<bool>) {
        if self.mode().contains(TermMode::ALT_SCREEN) { return (0, None); }
        let target = self.marks.base + i64::from(row);
        self.marks.pem.range(..=target).next_back().map_or((self.term.topmost_line().0, None),
            |(&at, &inside)| ((at - self.marks.base) as i32, Some(inside)))
    }

    pub fn line_to_cursor(&self, limit: i32) -> (i32, String) {
        let cursor = &self.term.grid().cursor;
        let first = self.buffer_chunk_start(cursor.point.line.0, 1, limit);
        let end = Point::new(cursor.point.line, cursor.point.column + usize::from(cursor.input_needs_wrap));
        (first, range_text(&self.term, Point::new(Line(first), Column(0)), end, usize::MAX))
    }

    pub fn record_pem_checkpoint(&mut self, row: i32, inside: bool) {
        if row <= 0 && !self.mode().contains(TermMode::ALT_SCREEN) {
            self.marks.pem.insert(self.marks.base + i64::from(row), inside);
        }
    }

    pub fn shell_integrated(&self) -> bool {
        self.marks.integrated
    }

    pub fn shell_command_running(&self) -> bool {
        self.marks.running.is_some()
    }

    pub fn at_shell_prompt(&self) -> bool {
        (self.marks.prompt_open || self.marks.input.is_some()) && !self.shell_command_running() && !self.mode().contains(TermMode::ALT_SCREEN)
    }

    pub(crate) fn command_oversized(&self) -> bool {
        self.marks.running.as_ref().is_some_and(|running| running.oversized)
    }

    pub fn running_command(&self) -> Option<&str> {
        self.marks.running.as_ref().map(|running| running.command.as_str())
    }

    pub fn jump_prompt(&mut self, older: bool) -> bool {
        if self.mode().contains(TermMode::ALT_SCREEN) {
            return false;
        }
        let anchor = self.marks.navigation.unwrap_or_else(|| {
            if self.display_offset() == 0 {
                let cursor = self.term.grid().cursor.point;
                let row = self.marks.base + i64::from(cursor.line.0);
                self.marks.prompts.iter().rev().find(|p| (self.marks.base..=row).contains(&p.row)).copied()
                    .unwrap_or(Position { row: self.marks.base, column: 0 })
            } else {
                Position { row: self.marks.base - self.display_offset() as i64, column: 0 }
            }
        });
        let target = if older {
            self.marks.prompts.range(..anchor).next_back()
        } else {
            self.marks.prompts.range((std::ops::Bound::Excluded(anchor), std::ops::Bound::Unbounded)).next()
        };
        let Some(&target) = target else { return false };
        self.marks.navigation = Some(target);
        let target_offset = (self.marks.base - target.row).max(0) as i32;
        self.term.scroll_display(Scroll::Delta(target_offset - self.display_offset() as i32));
        self.record_fixture_view();
        self.bump();
        true
    }

    pub fn latest_command_output(&self) -> Option<String> {
        self.command_output(self.marks.last_id).filter(|text| !text.is_empty())
    }

    fn marked_command_at(&self, cursor: Option<Point>) -> Option<MarkedCommand<'_>> {
        if self.mode().contains(TermMode::ALT_SCREEN) { return None; }
        let terminal_cursor = &self.term.grid().cursor;
        let absolute = |p: Point| Position { row: self.marks.base + i64::from(p.line.0), column: p.column.0 };
        let mut end = absolute(terminal_cursor.point);
        end.column += usize::from(terminal_cursor.input_needs_wrap);
        let at = cursor.map_or(end, absolute);
        let commands = &self.marks.commands;
        if let Some(running) = &self.marks.running {
            if let Some(start) = running.output {
                let floor = commands.last_key_value().map(|(_, c)| c.range.end);
                if (self.block_start(running.input.unwrap_or(start), floor)..=end).contains(&at) {
                    return Some(MarkedCommand { id: running.saved_id.unwrap_or(self.marks.last_id.saturating_add(1)), input: running.input, output: start..end, text: &running.command });
                }
            }
        }
        let (&id, command) = commands.iter().rev().find(|&(&id, c)| (self.command_start(id, c)..c.range.end).contains(&at))
            .or_else(|| commands.last_key_value())?;
        Some(MarkedCommand { id, input: command.input, output: command.range.clone(), text: &command.command })
    }

    fn command_start(&self, id: u64, command: &Command) -> Position {
        let floor = self.marks.commands.range(..id).next_back().map(|(_, c)| c.range.end);
        self.block_start(command.input.unwrap_or(command.range.start), floor)
    }

    fn block_start(&self, start: Position, floor: Option<Position>) -> Position {
        let line = Position { row: start.row, column: 0 };
        let floor = floor.unwrap_or(Position { row: i64::MIN, column: 0 });
        if floor > start { return line; }
        self.marks.prompts.range(floor..=start).next_back().map_or(line, |&prompt| prompt.min(line)).max(floor)
    }

    pub fn marked_command_id(&self, cursor: Option<Point>) -> Option<u64> { Some(self.marked_command_at(cursor)?.id) }

    pub fn command_block_at(&self, point: Point) -> Option<u64> {
        let block = self.marked_command_at(Some(point))?;
        let at = Position { row: self.marks.base + i64::from(point.line.0), column: point.column.0 };
        let floor = self.marks.commands.range(..block.id).next_back().map(|(_, c)| c.range.end);
        (self.block_start(block.input.unwrap_or(block.output.start), floor)..block.output.end).contains(&at).then_some(block.id)
    }

    fn block(&self, id: u64) -> Option<MarkedCommand<'_>> {
        if let Some(command) = self.command(id) {
            return Some(MarkedCommand { id, input: command.input, output: command.range.clone(), text: &command.command });
        }
        self.marked_command_at(None).filter(|block| block.id == id)
    }

    pub fn command_block_text(&self, id: u64) -> Option<&str> {
        Some(self.block(id)?.text)
    }

    pub fn command_block_output(&self, id: u64) -> Option<String> {
        let (start, end) = self.marks.bounds(&self.term, &self.block(id)?.output)?;
        Some(range_text(&self.term, start, end, usize::MAX))
    }

    pub fn select_block_output(&mut self, id: u64) -> bool {
        let Some(block) = self.block(id) else { return false };
        self.select_command_range(block.output, true)
    }

    pub(crate) fn search_command_bounds(&self, id: u64) -> Option<(Point, Point)> {
        let bounds = self.command_bounds(id).or_else(|| {
            let command = self.marked_command_at(None)?;
            (command.id == id).then(|| self.marks.bounds(&self.term, &command.output)).flatten()
        })?;
        self.inclusive_span(bounds.0, bounds.1)
    }

    pub fn marked_command_text(&self, cursor: Option<Point>) -> Option<String> {
        let MarkedCommand { input, output, text: stored, .. } = self.marked_command_at(cursor)?;
        if let Some((start, end)) = input.and_then(|p| self.marks.bounds(&self.term, &(p..output.start))) {
            let text = range_text(&self.term, start, end, usize::MAX);
            return Some(text.trim_end_matches('\n').to_owned()).filter(|s| !s.is_empty());
        }
        (!stored.is_empty()).then(|| stored.to_owned())
    }

    pub fn select_marked_command(&mut self, cursor: Option<Point>, output: bool) -> bool {
        let Some(MarkedCommand { input, output: range, .. }) = self.marked_command_at(cursor) else { return false };
        let range = if output { range } else if let Some(start) = input { start..range.start } else { return false };
        self.select_command_range(range, output)
    }

    fn select_command_range(&mut self, range: Range<Position>, output: bool) -> bool {
        let Some((start, mut end)) = self.marks.bounds(&self.term, &range) else { return false };
        if !output && end.column.0 == 0 && end.line > start.line {
            end.line -= 1;
            end.column = self.term.grid()[end.line].line_length();
        }
        let Some((first, last)) = self.inclusive_span(start, end) else { return false };
        self.start_selection(SelectionType::Simple, first, Side::Left);
        self.update_selection(last, Side::Right);
        self.reveal_line(first.line.0);
        true
    }

    fn command(&self, id: u64) -> Option<&Command> {
        if self.mode().contains(TermMode::ALT_SCREEN) { return None; }
        self.marks.commands.get(&id)
    }

    pub fn failed_command_context(&self) -> Option<(String, String)> {
        let id = self.marks.last_id;
        let command = self.command(id)?;
        if self.private_input() || command.status.unwrap_or(0) == 0 { return None; }
        let (mut start, end) = self.command_bounds(id)?;
        if end.line.0 - start.line.0 > 24 { start = Point::new(Line(end.line.0 - 24), Column(0)); }
        Some((command.command.clone(), range_text(&self.term, start, end, 4096)))
    }

    pub fn record_completed_commands(&mut self, enabled: bool) { self.marks.record_commands = enabled; }

    pub fn command_timing(&self, id: u64) -> Option<&CommandTiming> { Some(&self.command(id)?.timing) }

    fn summary(&self, id: u64, command: &Command) -> Option<CommandSummary> {
        self.marks.bounds(&self.term,&command.range)?;
        Some(CommandSummary { id, command: command.command.clone(), preview: command.preview.clone(), status: command.status })
    }

    pub fn command_history_len(&self) -> usize {
        if self.mode().contains(TermMode::ALT_SCREEN) { return 0; }
        self.marks.commands.values().filter(|c| self.marks.bounds(&self.term,&c.range).is_some()).count()
    }

    pub fn command_summary(&self, id: u64) -> Option<CommandSummary> {
        self.summary(id,self.command(id)?)
    }

    pub fn command_history(&self) -> Vec<CommandSummary> {
        if self.mode().contains(TermMode::ALT_SCREEN) { return Vec::new(); }
        self.marks.commands.iter().rev().filter_map(|(&id,command)| self.summary(id,command)).collect()
    }

    pub fn command_bounds(&self, id: u64) -> Option<(Point, Point)> {
        self.marks.bounds(&self.term, &self.command(id)?.range)
    }

    pub fn command_output(&self, id: u64) -> Option<String> {
        let (start, end) = self.command_bounds(id)?;
        Some(range_text(&self.term, start, end, usize::MAX))
    }

    pub fn reveal_command(&mut self, id: u64) -> bool {
        let Some((start, _)) = self.command_bounds(id) else { return false };
        let target = (-start.line.0).max(0);
        self.scroll(Scroll::Delta(target - self.display_offset() as i32));
        true
    }

    fn tail_selection(&self, max: usize) -> Option<TailSelection<&Command>> {
        let grid = self.term.grid();
        let is_wrapped = |line| grid[Line(line)][self.term.last_column()].flags.contains(Flags::WRAPLINE);
        let oldest = self.term.topmost_line().0;
        let newest_marker = self.marks.prompts.last().map(|prompt| prompt.row).into_iter()
            .chain(self.marks.commands_by_end.last().map(|&(row,_)| row)).max();
        let bottom = (oldest..=self.term.bottommost_line().0).rev().find(|&line| {
            grid[Line(line)].line_length().0 > 0 || newest_marker == Some(self.marks.base + i64::from(line))
        })?;
        let first = (oldest..bottom).rev().filter(|&line| !is_wrapped(line)).nth(max - 1).map_or(oldest, |line| line + 1);
        let visible = (self.marks.base + i64::from(first))..=(self.marks.base + i64::from(bottom));
        let lo = Position { row:*visible.start(),column:0 };
        let hi = Position { row:*visible.end(),column:usize::MAX };
        let prompts = self.marks.prompts.range(lo..=hi).copied().collect();
        let mut commands = Vec::with_capacity(max.min(self.marks.commands.len()));
        commands.extend(self.marks.commands_by_start.range((lo,0)..=(hi,u64::MAX)).filter_map(|&(_,id)| {
            let command = &self.marks.commands[&id];
            visible.contains(&command.range.end.row).then_some((id,command))
        }));
        Some(TailSelection { visible,prompts,commands })
    }

    pub fn saved_tail_snapshot(&self, max: usize) -> SavedTail {
        if max == 0 { return SavedTail::default(); }
        if !self.marks.positions_present() || self.mode().contains(TermMode::ALT_SCREEN) {
            return SavedTail { plain:self.tail_lines(max),..Default::default() };
        }
        let Some(selected) = self.tail_selection(max) else { return SavedTail::default() };
        let rows = selected.visible.clone().map(|absolute| {
            let row = &self.term.grid()[Line((absolute-self.marks.base) as i32)];
            let width = row.line_length().0;
            let mut text = String::with_capacity(width);
            let mut offsets = Vec::new();
            for (i,cell) in row[..][..width].iter().enumerate() {
                append_cell(&mut text,cell);
                if offsets.is_empty() && text.len() != i+1 { offsets.extend(0..=i); }
                if !offsets.is_empty() { offsets.push(text.len()); }
            }
            TailRow { width,offsets,text,wrapped:row[self.term.last_column()].flags.contains(Flags::WRAPLINE) }
        }).collect();
        let commands = selected.commands.into_iter().map(|(id,c)| (id,Command {
            timing:c.timing.clone(), input:c.input, range:c.range.clone(), command:c.command.clone(), preview:String::new(), status:c.status,
        })).collect();
        SavedTail { plain:Vec::new(),rows,selection:Some(TailSelection {visible:selected.visible,prompts:selected.prompts,commands}) }
    }

    pub fn saved_tail(&self, max: usize) -> Vec<String> {
        self.saved_tail_with(max, |text| std::borrow::Cow::Borrowed(text))
    }

    pub fn saved_tail_with(&self, max: usize, clean: impl Fn(&str) -> std::borrow::Cow<'_, str>) -> Vec<String> {
        if max == 0 { return Vec::new(); }
        if !self.marks.positions_present() || self.mode().contains(TermMode::ALT_SCREEN) {
            return self.tail_lines(max);
        }
        let Some(selected) = self.tail_selection(max) else { return Vec::new() };
        let first = (*selected.visible.start()-self.marks.base) as i32;
        let bottom = (*selected.visible.end()-self.marks.base) as i32;
        let grid = self.term.grid();
        let is_wrapped = |line| grid[Line(line)][self.term.last_column()].flags.contains(Flags::WRAPLINE);
        let markers = selected.markers(clean);
        let mut markers = markers.into_iter().peekable();
        let mut lines = Vec::new();
        let mut logical = String::new();
        for line in first..=bottom {
            let row = &grid[Line(line)];
            let width = row.line_length().0;
            let absolute = self.marks.base + i64::from(line);
            let mut col = 0;
            while let Some((position, marker)) = markers.next_if(|(p, _)| p.row == absolute) {
                for cell in &row[..][col..position.column] {
                    append_cell(&mut logical, cell);
                }
                logical.push_str(&marker);
                col = position.column;
            }
            for cell in &row[..][col..width.max(col)] {
                append_cell(&mut logical, cell);
            }
            if !is_wrapped(line) {
                lines.push(std::mem::take(&mut logical));
            }
        }
        if !logical.is_empty() { lines.push(logical); }
        lines
    }

    pub fn feed_saved_output(&mut self, bytes: &[u8]) {
        self.feed_replay_inner(bytes, true);
        self.marks.integrated = false;
    }
}

pub(crate) fn settle_wrap(cursor: &mut Cursor<Cell>, columns: usize) {
    if cursor.input_needs_wrap && cursor.point.column.0 + 1 < columns {
        cursor.input_needs_wrap = false;
        cursor.point.column += 1;
    }
}

fn resize_below_cursor(term: &mut Term<Listener>, size: Size) {
    let rows = term.screen_lines();
    let cursor = term.grid().cursor.point.line.0;
    let keep_history = size.rows > rows && size.cols == term.columns() && cursor + 1 < rows as i32;
    term.resize(size);
    let pulled = term.grid().cursor.point.line.0 - cursor;
    if keep_history && pulled > 0 {
        alacritty_terminal::vte::ansi::Handler::scroll_up(term, pulled as usize);
        let grid = term.grid_mut();
        grid.cursor.point.line -= pulled;
        grid.saved_cursor.point.line = Line((grid.saved_cursor.point.line.0 - pulled).max(0));
    }
}

pub(crate) fn append_cell(text: &mut String, cell: &Cell) {
    if crate::protected_output::masked(cell, text) { return; }
    if !cell.flags.intersects(Flags::LEADING_WIDE_CHAR_SPACER | Flags::WIDE_CHAR_SPACER) {
        text.push(cell.c);
        text.extend(cell.zerowidth().into_iter().flatten());
    }
}

#[cfg(test)]
#[path = "../test/command_marks.rs"]
pub(crate) mod tests;
