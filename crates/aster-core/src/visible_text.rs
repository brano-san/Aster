use aster_vt::{Flags, Terminal};
use std::ops::Range;

#[derive(Default)]
pub(crate) struct VisibleText {
    pub text: String,
    rows: Range<usize>,
    cols: usize,
    mapped: bool,
    cells: Vec<(usize, usize)>,
}

impl VisibleText {
    pub(crate) fn contains(&self, row: usize) -> bool { self.rows.contains(&row) }

    pub(crate) fn containing(&mut self, vt: &Terminal, mut row: usize) {
        while row > 0 {
            let mut wrap = false;
            vt.visible_row_with_selection(row - 1, None, |cell| wrap = cell.cell.flags.contains(Flags::WRAPLINE));
            if !wrap { break; }
            row -= 1;
        }
        self.read(vt, row);
    }

    pub(crate) fn read(&mut self, vt: &Terminal, first: usize) -> usize {
        let size = vt.size();
        let cols = size.cols;
        self.text.clear();
        self.text.reserve(cols);
        self.cells.clear();
        self.mapped = false;
        self.cols = cols;
        let mut next = first;
        while next < size.rows {
            let row = next;
            let mut wrap = false;
            vt.visible_row_with_selection(row, None, |cell| {
                wrap = cell.cell.flags.contains(Flags::WRAPLINE);
                let spacer = cell.cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
                let combining = cell.cell.zerowidth();
                if !self.mapped && (spacer || combining.is_some()) {
                    self.mapped = true;
                    self.cells.extend((0..(row - first) * cols + cell.col).map(|i| (first + i / cols, i % cols)));
                }
                if spacer { return; }
                self.text.push(cell.cell.c);
                if self.mapped { self.cells.push((row, cell.col)); }
                if let Some(extra) = combining {
                    self.text.extend(extra);
                    self.cells.extend(std::iter::repeat_n((row, cell.col), extra.len()));
                }
            });
            next += 1;
            if !wrap { break; }
        }
        self.rows = first..next;
        next
    }

    pub(crate) fn position(&self, row: usize, col: usize) -> Option<usize> {
        if !self.contains(row) || col >= self.cols { return None; }
        if !self.mapped { return Some((row - self.rows.start) * self.cols + col); }
        let at = self.cells.partition_point(|&point| point < (row, col));
        self.cells.get(at).filter(|p| p.0 == row).map(|_| at)
    }

    pub(crate) fn segments(&self, start: usize, end: usize) -> Vec<(usize, usize, usize)> {
        if self.mapped { return crate::links::segments(&self.cells, start, end); }
        if start >= end || end > self.rows.len() * self.cols { return Vec::new(); }
        let mut out = Vec::with_capacity((end - 1) / self.cols - start / self.cols + 1);
        for row in start / self.cols..=(end - 1) / self.cols {
            let base = row * self.cols;
            out.push((self.rows.start + row, start.saturating_sub(base), self.cols.min(end - base)));
        }
        out
    }
}

#[cfg(test)]
#[path = "../test/visible_text.rs"]
mod tests;
