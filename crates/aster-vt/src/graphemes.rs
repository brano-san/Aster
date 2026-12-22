use crate::{Column, Flags, Listener, Point};
use alacritty_terminal::term::{Term,cell::CellExtra};
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub(crate) const LIMIT: usize = 32;

pub(crate) fn joins(c: char) -> bool {
    matches!(c as u32, 0x1f3fb..=0x1f3ff | 0x1f1e6..=0x1f1ff | 0x1100..=0x11ff | 0xa960..=0xa97f | 0xd7b0..=0xd7ff)
}

pub(crate) enum Input {
    Base,
    Extend(Point, usize),
    Discard,
}

#[derive(Default)]
pub(crate) struct Clusters {
    pub forced: bool,
    pub requested: bool,
    pub last: Option<Point>,
    text: String,
    marks: [Option<(char,Arc<CellExtra>)>;8],
    length: usize,
    #[cfg(test)]
    pub segmentations: usize,
}

impl Clusters {
    pub fn combine(&mut self, cell: &mut crate::Cell, c: char) {
        if cell.extra.is_some() {
            cell.push_zerowidth(c);
            return;
        }
        let slot = &mut self.marks[c as usize % 8];
        if let Some((_,extra)) = slot.as_ref().filter(|(mark,_)| *mark == c) {
            cell.extra = Some(extra.clone());
        } else {
            cell.push_zerowidth(c);
            *slot = Some((c,cell.extra.clone().unwrap()));
        }
    }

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

    pub fn state(&self) -> (Option<Point>, String) { (self.last, self.text.clone()) }

    pub fn start(&mut self, term: &Term<Listener>) {
        self.last = Self::previous(term);
        self.text.clear();
        self.length = 0;
    }

    pub fn input(&mut self, term: &Term<Listener>, c: char) -> Input {
        if c.is_ascii() { return Input::Base; }
        let zero = c.width() == Some(0);
        if !zero && !self.enabled() { return Input::Base; }
        if !zero && !self.text.ends_with('\u{200d}') && !joins(c) { return Input::Base; }
        let previous = Self::previous(term);
        let point = previous.unwrap_or(term.grid().cursor.point);
        let cell = &term.grid()[point];
        let extra = cell.zerowidth().unwrap_or_default();
        if extra.len() >= LIMIT - 1 { return if zero { Input::Discard } else { Input::Base }; }
        if !self.enabled() || self.last != Some(point) || previous.is_none() { return Input::Base; }
        if self.length != extra.len() + 1 || !self.text.starts_with(cell.c) {
            self.text.clear();
            self.text.push(cell.c);
            self.text.extend(extra);
            self.length = 1 + extra.len();
        }
        self.text.push(c);
        self.length += 1;
        #[cfg(test)]
        { self.segmentations += 1; }
        if self.text.graphemes(true).nth(1).is_some() { return Input::Base; }
        Input::Extend(point, self.text.width().clamp(1, 2))
    }
}
