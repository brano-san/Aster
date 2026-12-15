use super::{Position, Terminal, TermMode};
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

pub struct CommandBlock<'a> {
    pub rows: Range<usize>,
    pub status: Option<i32>,
    pub sticky: Option<StickyCommand<'a>>,
}

pub struct StickyCommand<'a> {
    pub id: u64,
    pub command: &'a str,
    pub prompt_offset: usize,
    pub duration_ms: u64,
    pub running: bool,
}

struct Block<'a> {
    id: u64,
    input: Option<Position>,
    output: Position,
    end: Position,
    command: &'a str,
    status: Option<i32>,
    duration_ms: u64,
    running: bool,
}

impl Terminal {
    fn visible_block<'a>(&self, block: Block<'a>, top: i64, bottom: i64) -> Option<CommandBlock<'a>> {
        let input = block.input.unwrap_or(block.output);
        let prompt = self.marks.prompts.range(..=input).next_back().copied().unwrap_or(input);
        let start = prompt.row.max(top);
        let end = (block.end.row + i64::from(block.end.column != 0 || block.running)).max(prompt.row + 1).min(bottom);
        if start >= end { return None; }
        let sticky = (self.display_offset() > 0 && prompt.row < top && block.output.row <= top && self.size.rows >= 6 && !block.command.is_empty()).then(|| {
            let rows: usize = block.command.lines().map(|s| s.width().max(1).div_ceil(self.size.cols)).sum();
            (rows <= self.size.rows / 3).then(|| StickyCommand {
                id: block.id, command: block.command,
                prompt_offset: self.marks.base.saturating_sub(prompt.row).max(0) as usize,
                duration_ms: block.duration_ms, running: block.running,
            })
        }).flatten();
        Some(CommandBlock { rows: (start - top) as usize..(end - top) as usize, status: block.status, sticky })
    }

    pub fn has_command_blocks(&self) -> bool {
        !self.mode().contains(TermMode::ALT_SCREEN) && (!self.marks.commands.is_empty() || self.marks.running.is_some())
    }

    pub fn visible_command_blocks(&self) -> Vec<CommandBlock<'_>> {
        let mut blocks = Vec::new();
        if self.mode().contains(TermMode::ALT_SCREEN) { return blocks; }
        let top = self.marks.base - self.display_offset() as i64;
        let bottom = top + self.size.rows as i64;
        let lower = (Position { row: top, column: 0 }, 0);
        let upper = (Position { row: bottom, column: 0 }, 0);
        let starts = &self.marks.commands_by_start;
        for (_, id) in starts.range(..lower).next_back().into_iter().chain(starts.range(lower..upper)).chain(starts.range(upper..).next()) {
            let c = &self.marks.commands[id];
            let entry = Block { id: *id, input: c.input, output: c.range.start, end: c.range.end, command: &c.command, status: c.status, duration_ms: c.timing.duration_ms, running: false };
            if let Some(block) = self.visible_block(entry, top, bottom) { blocks.push(block); }
        }
        if let Some(c) = &self.marks.running {
            if let Some(output) = c.output {
                let cursor = &self.term.grid().cursor.point;
                let end = Position { row: self.marks.base + i64::from(cursor.line.0), column: cursor.column.0 };
                let entry = Block { id: c.saved_id.unwrap_or(self.marks.last_id.saturating_add(1)), input: c.input, output, end, command: &c.command, status: None, duration_ms: c.clock.map_or(0, |time| time.elapsed().as_millis() as u64), running: true };
                if let Some(block) = self.visible_block(entry, top, bottom) { blocks.push(block); }
            }
        }
        blocks
    }

    pub fn failure_ruler(&mut self) -> Option<crate::search::Ruler> {
        if self.mode().contains(TermMode::ALT_SCREEN) { return None; }
        let oldest = self.marks.base - self.history() as i64;
        if let Some((first,ruler)) = &self.marks.failure_rows {
            if *first == oldest { return Some(ruler.clone()); }
        }
        let ruler = crate::search::Ruler::new(self.failed_command_rows());
        self.marks.failure_rows = Some((oldest,ruler.clone()));
        Some(ruler)
    }

    pub fn failed_command_rows(&self) -> Vec<usize> {
        if self.mode().contains(TermMode::ALT_SCREEN) { return Vec::new(); }
        let oldest = self.marks.base - self.history() as i64;
        self.marks.failures.iter().filter_map(|(pos, _)| usize::try_from(pos.row - oldest).ok()).collect()
    }
}
