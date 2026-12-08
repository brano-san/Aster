use super::{Column, Dimensions, Flags, Line, LineLength, Listener, Marks, Point, Position, Side, Term, TermMode, Terminal};

fn same_input_style(a: &crate::Cell, b: &crate::Cell) -> bool {
    let attributes = Flags::BOLD | Flags::DIM | Flags::ITALIC | Flags::ALL_UNDERLINES;
    a.fg == b.fg && a.bg == b.bg && a.flags & attributes == b.flags & attributes
}

fn input_reference(term: &Term<Listener>, point: Point, start: Position, base: i64) -> Option<&crate::Cell> {
    let row = base + i64::from(point.line.0);
    if row == start.row && point.column.0 <= start.column { return None; }
    let grid = term.grid();
    let left = if point.column.0 > 0 {
        &grid[point.line][Column(point.column.0 - 1)]
    } else if point.line > term.topmost_line() && grid[Line(point.line.0 - 1)][term.last_column()].flags.contains(Flags::WRAPLINE) {
        &grid[Line(point.line.0 - 1)][term.last_column()]
    } else {
        return None;
    };
    if left.c != ' ' || left.flags.contains(Flags::WIDE_CHAR_SPACER) { return Some(left); }
    let under = grid[point.line][..].get(point.column.0);
    if let Some(cell) = under.filter(|cell| cell.c != ' ' && same_input_style(left, cell)) { return Some(cell); }
    let first = if row == start.row { start.column } else { 0 };
    grid[point.line][..][first..point.column.0].iter().rev().take_while(|cell| same_input_style(left, cell)).find(|cell| cell.c != ' ')
}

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
        grid.cursor.input_needs_wrap = false;
        self.input = None;
        self.input_end = None;
    }

    pub(crate) fn extend_input(&mut self, term: &Term<Listener>) {
        let Some(end) = &mut self.input_end else { return };
        if term.mode().contains(TermMode::ALT_SCREEN) { return; }
        let c = &term.grid().cursor;
        let cursor = Position { row: self.base + i64::from(c.point.line.0), column: c.point.column.0 + usize::from(c.input_needs_wrap) };
        let Some(start) = self.input.filter(|start| *start <= cursor) else { return };
        let reference = input_reference(term, Point::new(c.point.line, Column(cursor.column)), start, self.base);
        let mut visible = cursor;
        let mut line = c.point.line;
        let mut column = cursor.column;
        let previous = *end;
        *end = 'suffix: loop {
            let row = &term.grid()[line];
            let absolute = self.base + i64::from(line.0);
            let stop = self.right_prompt.filter(|p| p.row == absolute && p.column > column && p.column <= term.columns()
                && row[Column(p.column - 1)].c == ' ').map_or(term.columns(), |p| p.column);
            let mut blanks = 0;
            for (index, cell) in row[..][column..stop].iter().enumerate() {
                if cell.flags.contains(Flags::DIM) || reference.is_none_or(|left| !same_input_style(left, cell)) { break 'suffix visible; }
                if cell.c != ' ' || cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    let at = column + index;
                    if blanks >= 2 && at >= term.columns().div_ceil(2) && (Position { row: absolute, column: at - blanks }) >= previous {
                        self.right_prompt = Some(Position { row: absolute, column: at });
                        break 'suffix visible;
                    }
                    visible = Position { row: absolute, column: at + 1 };
                    blanks = 0;
                } else {
                    blanks += 1;
                }
            }
            if stop < term.columns() || line == term.bottommost_line() || !row[term.last_column()].flags.contains(Flags::WRAPLINE) {
                break if end.row <= absolute { visible } else { *end };
            }
            line += 1;
            column = 0;
        };
        if end.row == previous.row && end.column < previous.column && previous.column <= term.columns() && !self.erased_input_rows.contains(&end.row) {
            let row = &term.grid()[Line((end.row - self.base) as i32)];
            let plain = crate::Cell::default();
            if reference.is_some() && row[..][end.column..previous.column].iter().all(|cell|
                cell.c == ' ' && !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::DIM) && same_input_style(&plain, cell)) {
                *end = previous;
            }
        }
        if self.right_prompt.is_some_and(|prompt| *end >= prompt) { self.right_prompt = None; }
    }

    pub(crate) fn horizontal_jump(&mut self, term: &Term<Listener>, from: Point) {
        let to = term.grid().cursor.point;
        if !self.prompt_open || term.mode().contains(TermMode::ALT_SCREEN) || from.line != to.line || to.column.0 < term.columns().div_ceil(2) { return; }
        let row = self.base + i64::from(to.line.0);
        if self.input_end.is_some_and(|end| end.row > row) { return; }
        let first = self.input_end.filter(|end| end.row == row).map_or(from.column.0, |end| end.column.max(from.column.0));
        if to.column.0.saturating_sub(first) >= 2 && term.grid()[to.line][..][first..to.column.0].iter().all(|cell| cell.c == ' ' && !cell.flags.contains(Flags::WIDE_CHAR_SPACER)) {
            self.right_prompt = Some(Position { row, column: to.column.0 });
        }
    }

    pub(crate) fn begin_input_chunk(&mut self) { self.erased_input_rows.clear(); }

    pub(crate) fn erase_input_rows(&mut self, term: &Term<Listener>, first: Line, last: Line) {
        if term.mode().contains(TermMode::ALT_SCREEN) { return; }
        if let (Some(start), Some(end)) = (self.input, self.input_end) {
            let first = start.row.max(self.base + i64::from(first.0));
            let last = end.row.min(self.base + i64::from(last.0));
            self.erased_input_rows.extend(first..=last);
        }
    }

    pub(crate) fn printed_input(&mut self, term: &Term<Listener>, ch: char) {
        self.overwritten_space = None;
        if ch != ' ' || self.input_end.is_none() || term.mode().contains(TermMode::ALT_SCREEN) { return; }
        let c = &term.grid().cursor;
        let at = Position { row: self.base + i64::from(c.point.line.0), column: c.point.column.0 };
        if !c.input_needs_wrap && self.input.is_some_and(|start| start <= at) && self.input_end.is_some_and(|end| at < end) {
            self.overwritten_space = Some(at);
        }
    }

    pub(crate) fn backspaced(&mut self, term: &Term<Listener>) {
        let p = term.grid().cursor.point;
        let at = Position { row: self.base + i64::from(p.line.0), column: p.column.0 };
        if self.overwritten_space.take() == Some(at) { self.erase_input_rows(term, p.line, p.line); }
    }

    pub(crate) fn trim_input(&mut self, term: &Term<Listener>, below: bool) {
        let Some(end) = &mut self.input_end else { return };
        if term.mode().contains(TermMode::ALT_SCREEN) { return; }
        let c = &term.grid().cursor;
        let row = self.base + i64::from(c.point.line.0);
        if row == end.row || below && row < end.row {
            *end = (*end).min(Position { row, column: c.point.column.0.max(term.grid()[c.point.line].line_length().0) });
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
        if target.line < self.term.topmost_line() || target.line > self.term.bottommost_line() || target.column >= Column(self.size.cols) || position(target) < start || position(target).row > end.row || position(cursor) < start { return None; }
        let length = |line: Line| {
            let mut len = grid[line].line_length().0;
            if line == cursor.line { len = len.max(cursor.column.0); }
            if marks.base + i64::from(line.0) == end.row { len = end.column; }
            len.min(self.size.cols)
        };
        let len = length(target.line);
        let reference = input_reference(&self.term, cursor, start, marks.base);
        let cell = &grid[target];
        if target.column.0 >= len {
            if cell.c != ' ' || !same_input_style(cell, &crate::Cell::default()) { return None; }
            if target.column < grid[target.line].line_length() && reference.is_none_or(|left| !same_input_style(left, cell)) { return None; }
            if target.column.0 > len && position(target).row != end.row { return None; }
        }
        let flags = cell.flags;
        let after = flags.contains(Flags::WIDE_CHAR_SPACER) || side == Side::Right && !flags.contains(Flags::WIDE_CHAR);
        target.column.0 = (target.column.0 + usize::from(after)).min(len);
        let (first, last, sign) = if target >= cursor { (cursor, target, 1) } else { (target, cursor, -1) };
        let mut count = 0;
        for y in first.line.0..=last.line.0 {
            let line = Line(y);
            let row = &grid[line];
            let prefix = if marks.base + i64::from(y) == start.row { start.column }
                else if line > self.term.topmost_line() && grid[Line(y - 1)][self.term.last_column()].flags.contains(Flags::WRAPLINE) { 0 }
                else {
                    let original = i32::try_from(start.row - marks.base).ok().map(Line)?;
                    if original < self.term.topmost_line() || start.column == 0 || start.column > self.size.cols { return None; }
                    if !row[..][..start.column].iter().zip(&grid[original][..][..start.column]).all(|(a, b)| a.c == b.c) { return None; }
                    start.column
                };
            let from = if line == first.line { first.column.0 } else { prefix };
            if from < prefix || line == last.line && last.column.0 < prefix { return None; }
            let to = if line == last.line { last.column.0 } else { length(line) };
            let cells = &row[..][from.min(to)..to];
            let plain = crate::Cell::default();
            let blank = |c: &crate::Cell| c.c == ' ' && same_input_style(&plain, c);
            if sign > 0 && cells.iter().any(|c| c.flags.contains(Flags::DIM) || !blank(c) && reference.is_none_or(|left| !same_input_style(left, c))) { return None; }
            count += cells.iter().filter(|c| !c.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)).count() as isize;
            if line != last.line && !row[self.term.last_column()].flags.contains(Flags::WRAPLINE) { count += 1; }
        }
        Some(sign * count)
    }
}
