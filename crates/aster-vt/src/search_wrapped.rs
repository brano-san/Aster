

use crate::search::Span;
use std::sync::atomic::{AtomicBool,Ordering};
use crate::search_index::LineMatcher;
use crate::{Cell,Column,Flags,Point};
use alacritty_terminal::grid::Row;

#[cfg(test)]
std::thread_local!(pub(crate) static PEAK_MAP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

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
        self.extend(cols,range.map(|col| {
            let cell = &row[Column(col)];
            (col,cell.c,cell.flags)
        }));
    }

    pub fn isolated(&mut self, line: i64, cells: &[(char,Flags)]) {
        self.text.clear();
        self.widths.clear();
        self.start = (line,0);
        self.leading = false;
        self.text.reserve(cells.len());
        self.widths.reserve(cells.len());
        self.extend(cells.len(),cells.iter().enumerate().map(|(i,&(c,flags))| (i,c,flags)));
    }

    fn extend(&mut self, cols: usize, cells: impl Iterator<Item=(usize,char,Flags)>) {
        for (col,c,flags) in cells {
            if flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) { self.leading = true; continue; }
            if flags.contains(Flags::WIDE_CHAR_SPACER) { continue; }
            self.text.push(c);
            let wide = flags.contains(Flags::WIDE_CHAR) && col+1 < cols;
            self.widths.push(1 + u8::from(wide) + u8::from(std::mem::take(&mut self.leading)));
        }
        #[cfg(test)]
        PEAK_MAP.set(PEAK_MAP.get().max(self.text.capacity()+self.widths.capacity()));
    }

    pub fn finish(&mut self, cols: usize, matcher: &LineMatcher, cancelled: &AtomicBool, hit: impl FnMut(Span)) {
        self.matches(cols,matcher,cancelled,hit);
        *self = Self::default();
    }

    pub fn matches(&self, cols: usize, matcher: &LineMatcher, cancelled: &AtomicBool, mut hit: impl FnMut(Span)) {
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
    }
}

#[cfg(test)]
#[path = "../test/search_wrapped.rs"]
mod tests;
