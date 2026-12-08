use super::{Column, Dimensions, Flags, Line, LineLength, Listener, Marks, Point, Position, Side, Term, TermMode, Terminal};

impl Marks {
    pub(crate) fn clear_prompt_before_resize(&mut self, term: &mut Term<Listener>) {
        let Some(prompt) = self.redraw_prompt.filter(|_| self.prompt_open && !term.mode().contains(TermMode::ALT_SCREEN)) else { return };
        let c = &term.grid().cursor;
        let cursor = Position { row: self.base + i64::from(c.point.line.0), column: c.point.column.0 + usize::from(c.input_needs_wrap) };
        if cursor < prompt || self.input_end.is_some_and(|end| cursor > end) { return; }
        let first = (prompt.row - self.base) as i32;
        let last = term.bottommost_line().0;
        if first < term.topmost_line().0 || first > last { return; }
        let grid = term.grid_mut();
        let blank = crate::Cell::default();
        for line in first..=last { grid[Line(line)].reset(&blank); }
        grid.cursor.point = Point::new(Line(first.max(0)), Column(0));
        grid.cursor.input_needs_wrap = false;
        self.input = None;
        self.input_end = None;
    }

    pub(crate) fn extend_input(&mut self, term: &Term<Listener>) {
        let Some(end) = &mut self.input_end else { return };
        if term.mode().contains(TermMode::ALT_SCREEN) { return; }
        let c = &term.grid().cursor;
        *end = (*end).max(Position { row: self.base + i64::from(c.point.line.0), column: c.point.column.0 + usize::from(c.input_needs_wrap) });
    }

    pub(crate) fn trim_input(&mut self, term: &Term<Listener>, below: bool) {
        let Some(end) = &mut self.input_end else { return };
        if term.mode().contains(TermMode::ALT_SCREEN) { return; }
        let c = &term.grid().cursor;
        let row = self.base + i64::from(c.point.line.0);
        if row == end.row || below && row < end.row {
            *end = Position { row, column: c.point.column.0.max(term.grid()[c.point.line].line_length().0) };
        }
    }
}

impl Terminal {
    pub fn input_cursor_delta(&self, mut target: Point, side: Side) -> Option<isize> {
        if self.mode().intersects(TermMode::ALT_SCREEN | TermMode::MOUSE_MODE) { return None; }
        let marks = &self.marks;
        let start = marks.input?;
        let end = marks.input_end?;
        let grid = self.term.grid();
        let c = &grid.cursor;
        let cursor = Point::new(c.point.line, Column(c.point.column.0 + usize::from(c.input_needs_wrap)));
        let position = |point: Point| Position { row: marks.base + i64::from(point.line.0), column: point.column.0 };
        let end = end.max(position(cursor));
        if target.line < self.term.topmost_line() || target.line > self.term.bottommost_line() || target.column >= Column(self.size.cols) || !(start..=end).contains(&position(target)) || position(cursor) < start { return None; }
        let length = |line: Line| {
            let mut len = grid[line].line_length().0;
            if line == cursor.line { len = len.max(cursor.column.0); }
            if marks.base + i64::from(line.0) == end.row { len = len.max(end.column); }
            len.min(self.size.cols)
        };
        let len = length(target.line);
        if target.column.0 > len { return None; }
        let flags = grid[target].flags;
        let after = flags.contains(Flags::WIDE_CHAR_SPACER) || side == Side::Right && !flags.contains(Flags::WIDE_CHAR);
        target.column.0 = (target.column.0 + usize::from(after)).min(len);
        let (first, last, sign) = if target >= cursor { (cursor, target, 1) } else { (target, cursor, -1) };
        let mut count = 0;
        for y in first.line.0..=last.line.0 {
            let line = Line(y);
            let row = &grid[line];
            let from = if line == first.line { first.column.0 } else { 0 };
            let to = if line == last.line { last.column.0 } else { length(line) };
            count += row[..][from.min(to)..to].iter().filter(|c| !c.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)).count() as isize;
            if line != last.line && !row[self.term.last_column()].flags.contains(Flags::WRAPLINE) { count += 1; }
        }
        Some(sign * count)
    }
}
