

use crate::{Column, FairMutex, Flags, Line, Point, Size, Terminal};
use crate::buffer_text::{LogicalCell,LogicalLine};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::cell::LineLength;
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone,Copy,PartialEq,Eq)]
pub struct BufferVersion {
    output: u64,
    history: (u64,i64),
    size: Size,
    top: i32,
    archive: u64,
}

pub struct Fragment {
    pub line: LogicalLine,
    pub continued: bool,
    pub wraps: bool,
}

#[derive(Clone)]
pub struct BufferSnapshot {
    pub archive: Arc<crate::archive::Snapshot>,
    pub pages: Arc<[String]>,
}

impl Terminal {
    pub fn buffer_version(&self) -> BufferVersion {
        BufferVersion { output:self.output_seq(),history:self.history_coordinates.unwrap_or_default(),size:self.size,top:self.buffer_lines().0,archive:self.archive_generation() }
    }

    pub fn buffer_fragment(&self, version: BufferVersion, first: i32, rows: usize, map: Range<(i32,usize)>) -> Option<Fragment> {
        let (top,bottom) = self.buffer_lines();
        if self.buffer_version() != version || !(top..=bottom).contains(&first) || rows == 0 { return None; }
        let count = rows.min(self.page_rows());
        let last = bottom.min(first.saturating_add(count as i32-1));
        let line = self.mapped_line(first,last,map);
        let continued = first > top && self.wraps(first-1);
        let wraps = self.wraps(line.last) && line.last < bottom;
        Some(Fragment { line,continued,wraps })
    }

    pub(crate) fn mapped_line(&self, first: i32, last: i32, map: Range<(i32,usize)>) -> LogicalLine {
        let mut line = LogicalLine { first,last:first,text:String::new(),cells:Vec::new() };
        for row in first..=last {
            let current = &self.term.grid()[Line(row)];
            for col in 0..current.line_length().0 {
                let cell = &current[Column(col)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) { continue; }
                let start = line.text.len();
                crate::command_marks::append_cell(&mut line.text,cell);
                let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
                if (row,col) < map.end && (row,col+width) > map.start {
                    line.cells.push(LogicalCell { private:cell.flags.contains(crate::protected_output::PRIVATE),bytes:start..line.text.len(),row,columns:col..col+width });
                }
            }
            line.last = row;
            if !self.wraps(row) { break; }
        }
        line
    }

    fn page_rows(&self) -> usize { (8192/self.size.cols).clamp(1,128) }

    fn wraps(&self, row: i32) -> bool {
        self.term.grid()[Line(row)][self.term.last_column()].flags.contains(Flags::WRAPLINE)
    }

    fn export_rows(&self, first: i32, last: i32, more: bool, carry: bool) -> String {
        let mut out = if self.protected_output.is_none() {
            let mut end = self.term.last_column();
            if more && end.0 > 0 && self.term.grid()[Line(last)][end].flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) { end.0 -= 1; }
            self.term.bounds_to_string(Point::new(Line(first),Column(0)),Point::new(Line(last),end))
        } else {
            let mut text = if carry { String::from("<secret>") } else { String::new() };
            for row in first..=last {
                let cells = &self.term.grid()[Line(row)];
                for cell in &cells[..cells.line_length()] {
                    if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                        crate::command_marks::append_cell(&mut text,cell);
                    }
                }
                if row < last && !self.wraps(row) { text.push('\n'); }
            }
            if carry { text.drain(.."<secret>".len()); }
            text
        };
        if more && !self.wraps(last) { out.push('\n'); }
        out
    }

    pub fn buffer_snapshot(shared: &FairMutex<Self>, cancelled: impl Fn() -> bool) -> Option<BufferSnapshot> {
        if cancelled() { return None; }
        let (version,archive,mut row,bottom) = {
            let t = shared.lock();
            let (top,bottom) = t.buffer_lines();
            (t.buffer_version(),Arc::new(t.archive_snapshot()),top,bottom)
        };
        let mut pages = Vec::new();
        let mut carry = false;
        while row <= bottom {
            if cancelled() { return None; }
            let t = shared.lock();
            if t.buffer_version() != version { return None; }
            let last = bottom.min(row+t.page_rows() as i32-1);
            let text = t.export_rows(row,last,last<bottom,carry);
            drop(t);
            carry = text.ends_with("<secret>") || carry && text.is_empty();
            pages.push(text);
            row = last + 1;
        }
        Some(BufferSnapshot { archive,pages:pages.into() })
    }
}

#[cfg(test)]
#[path = "../test/buffer_snapshot.rs"]
mod tests;
