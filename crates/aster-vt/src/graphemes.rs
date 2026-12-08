use crate::{Column, Flags, Listener, Point};
use alacritty_terminal::term::Term;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub(crate) struct Clusters {
    pub forced: bool,
    pub requested: bool,
    pub last: Option<Point>,
}

impl Clusters {
    pub fn enabled(&self) -> bool { self.requested || self.forced }

    pub fn set(&mut self, requested: bool) {
        self.requested = requested;
        self.last = None;
    }

    pub fn previous(term: &Term<Listener>) -> Option<Point> {
        let grid = term.grid();
        let cursor = &grid.cursor;
        let end = cursor.point.column.0 + usize::from(cursor.input_needs_wrap);
        let mut col = end.checked_sub(1)?;
        if grid[cursor.point.line][Column(col)].flags.contains(Flags::WIDE_CHAR_SPACER) { col = col.checked_sub(1)?; }
        Some(Point::new(cursor.point.line, Column(col)))
    }

    pub fn continuation(&self, term: &Term<Listener>, c: char) -> Option<(Point, usize)> {
        if c.is_ascii() { return None; }
        let point = self.last?;
        if Self::previous(term)? != point { return None; }
        let cell = &term.grid()[point];
        let mut cluster = String::new();
        cluster.push(cell.c);
        if let Some(extra) = cell.zerowidth() { cluster.extend(extra); }
        cluster.push(c);
        (cluster.graphemes(true).nth(1).is_none()).then(|| (point, cluster.width().clamp(1,2)))
    }
}
