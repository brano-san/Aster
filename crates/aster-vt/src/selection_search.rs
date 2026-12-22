

use crate::{Column,Line,Point,Terminal};
use crate::buffer_snapshot::BufferVersion;
use alacritty_terminal::index::{Boundary,Direction};
use alacritty_terminal::term::search::RegexSearch;

pub struct Prepared {
    regex: RegexSearch,
    overlap: usize,
}

#[derive(Debug,PartialEq,Eq)]
pub enum Step { Pending, Found(Point), Absent, Changed }

pub struct Cursor<'a> {
    query: &'a mut Prepared,
    version: BufferVersion,
    origin: Point,
    backwards: bool,
    wrap: Option<Point>,
    consumed: usize,
}

impl Prepared {
    pub fn new(query: &str) -> Option<Self> {
        if query.is_empty() { return None; }
        let regex = crate::search::compile(query,Default::default()).ok()?;
        Some(Self { regex,overlap:query.chars().count().saturating_mul(3) })
    }

    pub fn cursor(&mut self, t: &Terminal, line: i32, col: usize, backwards: bool) -> Cursor<'_> {
        let point = Point::new(Line(line),Column(col)).grid_clamp(&t.term,Boundary::Grid);
        let origin = if backwards { point.sub(&t.term,Boundary::None,1) } else { point.add(&t.term,Boundary::None,1) };
        Cursor { query:self,version:t.buffer_version(),origin,backwards,wrap:None,consumed:0 }
    }
}

impl Cursor<'_> {
    pub fn step(&mut self, t: &Terminal) -> Step {
        if self.version != t.buffer_version() { return Step::Changed; }
        let (top,bottom) = t.buffer_lines();
        let cols = t.size.cols;
        let total = (bottom-top+1) as usize * cols;
        let backwards = self.backwards;
        let index = |point:Point| {
            let at = (point.line.0-top) as usize * cols + point.column.0;
            if backwards { total-1-at } else { at }
        };
        let point = |at:usize| {
            let at = if backwards { total-1-at } else { at };
            Point::new(Line(top+(at/cols) as i32),Column(at%cols))
        };
        if self.consumed < total {
            let stop = (self.consumed + 8192).min(total);
            let mut end = (stop + self.query.overlap).min(total)-1;
            while end+1 < total && t.term.grid()[point(end)].flags.intersects(if backwards {
                crate::Flags::WIDE_CHAR_SPACER
            } else {
                crate::Flags::WIDE_CHAR | crate::Flags::LEADING_WIDE_CHAR_SPACER
            }) { end += 1; }
            let direction = if backwards { Direction::Left } else { Direction::Right };
            let matches = crate::search_matches::Matches::new(point(self.consumed),point(end),direction,&t.term,&mut self.query.regex);
            self.consumed = stop;
            for hit in matches {
                let (begin,last) = if backwards { (*hit.end(),*hit.start()) } else { (*hit.start(),*hit.end()) };
                if index(begin) >= stop { break; }
                self.consumed = self.consumed.max(index(last)+1);
                let found = *hit.start();
                if index(found) >= index(self.origin) { return Step::Found(found); }
                self.wrap.get_or_insert(found);
            }
            if self.consumed < total {
                while self.consumed < total && t.term.grid()[point(self.consumed)].flags.intersects(if backwards {
                    crate::Flags::WIDE_CHAR | crate::Flags::LEADING_WIDE_CHAR_SPACER
                } else {
                    crate::Flags::WIDE_CHAR_SPACER
                }) { self.consumed += 1; }
                if self.consumed < total { return Step::Pending; }
            }
        }
        self.wrap.map_or(Step::Absent,Step::Found)
    }
}

#[cfg(test)]
#[path = "../test/selection_search.rs"]
mod tests;
