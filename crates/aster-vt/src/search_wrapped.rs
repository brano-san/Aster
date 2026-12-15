

use crate::search::Span;
use std::sync::atomic::{AtomicBool,Ordering};
use crate::search_index::LineMatcher;
use crate::{Cell,Column,Flags,Point};
use alacritty_terminal::grid::Row;

#[derive(Default)]
pub(crate) struct Wrapped {
    text: String,
    widths: Vec<u8>,
    start: (i64,usize),
    leading: bool,
}

impl Wrapped {
    pub fn first(&self) -> Option<i64> { (!self.text.is_empty()).then_some(self.start.0) }

    pub fn push(&mut self, line: i64, row: &Row<Cell>, scope: Option<(Point,Point)>) {
        let cols = row[..].len();
        let mut range = 0..cols;
        if let Some((a,b)) = scope {
            if line == i64::from(a.line.0) { range.start = a.column.0; }
            if line == i64::from(b.line.0) { range.end = (b.column.0+1).min(cols); }
        }
        if self.text.is_empty() && !self.leading { self.start = (line,range.start); }
        for col in range {
            let cell = &row[Column(col)];
            if cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) { self.leading = true; continue; }
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) { continue; }
            self.text.push(cell.c);
            let wide = cell.flags.contains(Flags::WIDE_CHAR) && col+1 < cols;
            self.widths.push(1 + u8::from(wide) + u8::from(std::mem::take(&mut self.leading)));
        }
    }

    pub fn finish(&mut self, cols: usize, matcher: &LineMatcher, cancelled: &AtomicBool, mut hit: impl FnMut(Span)) {
        let mut cells = self.text.char_indices().zip(&self.widths);
        let mut pos = self.start.1;
        let mut remaining = 4096;
        let mut consumed = 0;
        let absolute = |at:usize| (self.start.0+(at/cols) as i64,at%cols);
        matcher(&self.text,&mut |m| {
            if cancelled.load(Ordering::Relaxed) || m.is_empty() || m.start < consumed || m.end > self.text.len() { return; }
            let mut start = None;
            for ((i,c),width) in cells.by_ref() {
                if remaining == 0 { remaining = 4096; if cancelled.load(Ordering::Relaxed) { return; } }
                remaining -= 1;
                if i == m.start { start = Some(absolute(pos)); }
                pos += usize::from(*width);
                consumed = i+c.len_utf8();
                if consumed >= m.end {
                    if let Some(start) = start.filter(|_| consumed == m.end) { hit(Span { start,end:absolute(pos-1) }); }
                    break;
                }
            }
        });
        *self = Self::default();
    }
}

#[cfg(test)]
#[path = "../test/search_wrapped.rs"]
mod tests;
