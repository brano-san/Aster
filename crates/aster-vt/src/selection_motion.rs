use crate::search_matches::Matches;
use crate::{Column, Flags, Line, Point, Terminal};
use alacritty_terminal::grid::{BidirectionalIterator, Dimensions};
use alacritty_terminal::index::{Boundary, Direction};

impl Terminal {
    pub fn matching_bracket(&self, origin: Point) -> Option<Point> {
        let grid = self.term.grid();
        let origin = origin.grid_clamp(&self.term, Boundary::Grid);
        let origin = (origin.column.0..self.term.columns()).map(|col| Point::new(origin.line, Column(col)))
            .find(|&point| "()[]{}<>".contains(grid[point].c))?;
        let start = grid[origin].c;
        let (mate, forward) = match start {
            '(' => (')', true), ')' => ('(', false),
            '[' => (']', true), ']' => ('[', false),
            '{' => ('}', true), '}' => ('{', false),
            '<' => ('>', true), '>' => ('<', false),
            _ => return None,
        };
        let mut cells = grid.iter_from(origin);
        let mut depth = 1;
        while let Some(cell) = if forward { cells.next() } else { cells.prev() } {
            if origin.line.0.abs_diff(cell.point.line.0) >= 1000 { break; }
            if cell.c == start { depth += 1; }
            if cell.c == mate {
                depth -= 1;
                if depth == 0 { return Some(cell.point); }
            }
        }
        None
    }

    pub fn word_end(&self, origin: Point, whitespace_only: bool) -> Option<Point> {
        let grid = self.term.grid();
        let origin = origin.grid_clamp(&self.term, Boundary::Grid);
        let mut last: Option<(Point, bool)> = None;
        for cell in grid.iter_from(origin) {
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) { continue; }
            let word = whitespace_only || cell.c.is_alphanumeric() || cell.c == '_';
            if let Some((point, class)) = last {
                let hard_break = cell.point.line != point.line && !grid[Point::new(point.line, self.term.last_column())].flags.contains(Flags::WRAPLINE);
                if hard_break || class != word || cell.c.is_whitespace() { return Some(point); }
            }
            if !cell.c.is_whitespace() { last = Some((cell.point, word)); }
        }
        last.map(|(point, _)| point)
    }

    pub fn selection_search(&self, query: &str, line: i32, col: usize, backwards: bool) -> Option<Point> {
        if query.is_empty() { return None; }
        let mut regex = crate::search::compile(query, Default::default()).ok()?;
        let point = Point::new(Line(line), Column(col)).grid_clamp(&self.term, Boundary::Grid);
        let (origin, direction) = if backwards {
            (point.sub(&self.term, Boundary::None, 1), Direction::Left)
        } else {
            (point.add(&self.term, Boundary::None, 1), Direction::Right)
        };
        let (first, last) = (Point::new(self.term.topmost_line(), Column(0)), Point::new(self.term.bottommost_line(), self.term.last_column()));
        let (first, last) = if backwards { (last, first) } else { (first, last) };
        let edge = if backwards { self.term.line_search_right(origin) } else { self.term.line_search_left(origin) };
        let mut passed = None;
        for hit in Matches::new(edge, last, direction, &self.term, &mut regex) {
            let found = *hit.start();
            if if backwards { found <= origin } else { found >= origin } { return Some(found); }
            passed.get_or_insert(found);
        }
        if edge == first { return passed; }
        let before = if backwards { edge.add(&self.term, Boundary::None, 1) } else { edge.sub(&self.term, Boundary::None, 1) };
        let wrapped = Matches::new(first, before, direction, &self.term, &mut regex).next().map(|hit| *hit.start());
        wrapped.or(passed)
    }
}
