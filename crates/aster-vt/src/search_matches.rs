use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Boundary, Column, Direction, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::{Match, RegexSearch};
use alacritty_terminal::term::Term;

pub(crate) struct Matches<'a, T> {
    term: &'a Term<T>,
    regex: &'a mut RegexSearch,
    direction: Direction,
    point: Point,
    stop: Point,
    end: Point,
    done: bool,
}

impl<'a, T> Matches<'a, T> {
    pub fn new(start: Point, end: Point, direction: Direction, term: &'a Term<T>, regex: &'a mut RegexSearch) -> Self {
        let mut matches = Self { term, regex, direction, point: start, stop: end, end, done: false };
        if !matches.passed(end) { matches.end = matches.whole_end(); }
        matches.bound();
        matches
    }

    fn whole_end(&self) -> Point {
        let spacer = self.term.grid()[self.end].flags.contains(Flags::LEADING_WIDE_CHAR_SPACER);
        match self.direction {
            Direction::Right if spacer && self.end.line < self.term.bottommost_line() => self.end.sub(self.term, Boundary::Grid, 1),
            Direction::Right if spacer => self.end,
            direction => self.term.expand_wide(self.end, direction),
        }
    }

    fn separated(&self, line: i32) -> bool {
        let grid = self.term.grid();
        if line >= self.term.bottommost_line().0 { return false; }
        let last = grid[crate::Line(line)][self.term.last_column()].flags;
        let wide = grid[crate::Line(line + 1)][Column(0)].flags.contains(Flags::WIDE_CHAR);
        last.contains(Flags::LEADING_WIDE_CHAR_SPACER) && !wide
            || !last.contains(Flags::WRAPLINE) && (wide || last.contains(Flags::WIDE_CHAR_SPACER))
    }

    fn row_end(&self, line: i32) -> Point {
        let mut end = Point::new(crate::Line(line), self.term.last_column());
        if self.separated(line) && self.term.grid()[end].flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) { end.column -= 1; }
        end
    }

    fn passed(&self, limit: Point) -> bool {
        match self.direction { Direction::Right => self.point > limit, Direction::Left => self.point < limit }
    }

    fn bound(&mut self) {
        loop {
            if self.passed(self.end) { self.done = true; return; }
            let (from, to) = (self.point.line.0, self.end.line.0);
            self.stop = match self.direction {
                Direction::Right => (from..=to).find(|&line| self.separated(line)).map_or(self.end, |line| self.end.min(self.row_end(line))),
                Direction::Left => (to..from).rev().find(|&line| self.separated(line)).map_or(self.end, |line| Point::new(crate::Line(line + 1), Column(0))),
            };
            if !self.passed(self.stop) { return; }
            self.leave();
            if self.done { return; }
        }
    }

    fn leave(&mut self) {
        let line = self.stop.line.0;
        if self.stop.line == self.end.line { self.done = true; return; }
        self.point = match self.direction {
            Direction::Right => Point::new(crate::Line(line + 1), Column(0)),
            Direction::Left => self.row_end(line - 1),
        };
    }
}

impl<T> Iterator for Matches<'_, T> {
    type Item = Match;

    fn next(&mut self) -> Option<Match> {
        while !self.done {
            let found = match self.direction {
                Direction::Right => self.term.regex_search_right(self.regex, self.point, self.stop),
                Direction::Left => self.term.regex_search_left(self.regex, self.point, self.stop),
            };
            if let Some(found) = &found {
                self.point = *found.end();
                if self.point != self.stop && !self.passed(self.stop) {
                    let next = self.term.expand_wide(self.point, self.direction);
                    self.point = match self.direction {
                        Direction::Right => next.add(self.term, Boundary::None, 1),
                        Direction::Left => next.sub(self.term, Boundary::None, 1),
                    };
                    if !self.passed(self.stop) { return Some(found.clone()); }
                }
            }
            self.leave();
            if !self.done { self.bound(); }
            if found.is_some() { return found; }
        }
        None
    }
}
