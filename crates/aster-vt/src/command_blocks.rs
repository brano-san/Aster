use super::{Position, Terminal, TermMode};
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

pub struct CommandBlock {
    pub rows: Range<usize>,
    pub status: Option<i32>,
    pub sticky: Option<StickyCommand>,
}

pub struct StickyCommand {
    pub command: String,
    pub prompt_offset: usize,
    pub duration_ms: u64,
    pub running: bool,
}

struct Block<'a> {
    input: Option<Position>,
    output: Position,
    end: Position,
    command: &'a str,
    status: Option<i32>,
    duration_ms: u64,
    running: bool,
}

impl Terminal {
    fn visible_block(&self, block: Block<'_>, top: i64, bottom: i64) -> Option<CommandBlock> {
        let input = block.input.unwrap_or(block.output);
        let prompt = self.marks.prompts.range(..=input).next_back().copied().unwrap_or(input);
        let start = prompt.row.max(top);
        let end = (block.end.row + i64::from(block.end.column != 0 || block.running)).max(prompt.row + 1).min(bottom);
        if start >= end { return None; }
        let sticky = (self.display_offset() > 0 && prompt.row < top && block.output.row <= top && self.size.rows >= 6 && !block.command.is_empty()).then(|| {
            let rows: usize = block.command.lines().map(|s| s.width().max(1).div_ceil(self.size.cols)).sum();
            (rows <= self.size.rows / 3).then(|| StickyCommand {
                command: block.command.lines().collect::<Vec<_>>().join(" "),
                prompt_offset: self.marks.base.saturating_sub(prompt.row).max(0) as usize,
                duration_ms: block.duration_ms, running: block.running,
            })
        }).flatten();
        Some(CommandBlock { rows: (start - top) as usize..(end - top) as usize, status: block.status, sticky })
    }

    pub fn visible_command_blocks(&self) -> Vec<CommandBlock> {
        let mut blocks = Vec::new();
        if self.mode().contains(TermMode::ALT_SCREEN) { return blocks; }
        let top = self.marks.base - self.display_offset() as i64;
        let bottom = top + self.size.rows as i64;
        let lower = (Position { row: top, column: 0 }, 0);
        let upper = (Position { row: bottom, column: 0 }, 0);
        let starts = &self.marks.commands_by_start;
        for (_, id) in starts.range(..lower).next_back().into_iter().chain(starts.range(lower..upper)).chain(starts.range(upper..).next()) {
            let c = &self.marks.commands[id];
            let entry = Block { input: c.input, output: c.range.start, end: c.range.end, command: &c.command, status: c.status, duration_ms: c.timing.duration_ms, running: false };
            if let Some(block) = self.visible_block(entry, top, bottom) { blocks.push(block); }
        }
        if let Some(c) = &self.marks.running {
            if let Some(output) = c.output {
                let cursor = &self.term.grid().cursor.point;
                let end = Position { row: self.marks.base + i64::from(cursor.line.0), column: cursor.column.0 };
                let entry = Block { input: c.input, output, end, command: &c.command, status: None, duration_ms: c.clock.map_or(0, |time| time.elapsed().as_millis() as u64), running: true };
                if let Some(block) = self.visible_block(entry, top, bottom) { blocks.push(block); }
            }
        }
        blocks
    }

    pub fn failed_command_rows(&self) -> Vec<usize> {
        if self.mode().contains(TermMode::ALT_SCREEN) { return Vec::new(); }
        let oldest = self.marks.base - self.history() as i64;
        self.marks.failures.iter().filter_map(|(pos, _)| usize::try_from(pos.row - oldest).ok()).collect()
    }
}
