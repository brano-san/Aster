use aster_vt::{Flags, Palette, Rgb, Terminal};

#[derive(PartialEq)]
pub(crate) struct Ink {
    pub col: usize,
    pub c: char,
    pub flags: Flags,
    pub selected: bool,
    pub two: bool,
    pub fg: Rgb,
    pub bg: Rgb,
    pub underline: Option<Rgb>,
    pub has_marks: bool,
}

#[derive(Default)]
pub(crate) struct Cells {
    pub run: crate::view::CellRun,
    pub overview_remaining: usize,
    #[cfg(test)]
    pub unlocked_uploads: usize,
    pub ink: Vec<Ink>,
    previous: Vec<Ink>,
    candidate: Option<crate::panes::PaneId>,
    previous_valid: bool,
    pub marks: Vec<char>,
    pub mark_ends: Vec<usize>,
    pub foreground: Vec<aster_gfx::render::Instance>,
    peak: [usize; 3],
    frames: u8,
}

impl Cells {
    pub fn clear(&mut self) {
        self.ink.clear();
        self.marks.clear();
        self.mark_ends.clear();
    }

    pub fn select(&mut self, candidate: Option<crate::panes::PaneId>) {
        if self.candidate != candidate { self.previous_valid = false; }
        self.candidate = candidate;
    }

    pub fn same_row(&self, pane: crate::panes::PaneId, previous: std::ops::Range<usize>, start: usize) -> bool {
        self.previous_valid && self.candidate == Some(pane) && self.previous.get(previous) == Some(&self.ink[start..])
    }

    pub fn finish_pane(&mut self, pane: crate::panes::PaneId, complete: bool, instances: &mut Vec<aster_gfx::render::Instance>) {
        self.peak[0] = self.peak[0].max(self.ink.len());
        self.peak[1] = self.peak[1].max(self.marks.len());
        self.peak[2] = self.peak[2].max(self.foreground.len());
        instances.append(&mut self.foreground);
        if self.candidate == Some(pane) {
            self.previous_valid = complete && self.ink.capacity() <= 16_384 && self.mark_ends.is_empty();
            if self.previous_valid { std::mem::swap(&mut self.ink, &mut self.previous); }
        }
        self.clear();
    }

    pub fn finish_frame(&mut self, resizing: bool) {
        if resizing { return; }
        self.frames += 1;
        if self.frames < 16 { return; }
        self.frames = 0;
        let [ink, marks, images] = std::mem::take(&mut self.peak);
        trim(&mut self.ink, ink.max(2048));
        if !self.previous_valid { self.previous = Vec::new(); }
        trim(&mut self.marks, marks.max(256));
        trim(&mut self.mark_ends, marks.max(256));
        trim(&mut self.foreground, images.max(16));
    }

    pub fn capture(&mut self, terminal: &Terminal, line: usize, selection: Option<(usize, usize)>, palette: &Palette, masked: bool, mut paint: impl FnMut(usize, usize, Rgb)) {
        let overrides = terminal.colors();
        let default = palette.background(overrides);
        let mut run: Option<(usize, usize, Rgb)> = None;
        terminal.visible_row_with_selection(line, selection, |v| {
            let flags = v.cell.flags;
            if flags.contains(Flags::WIDE_CHAR_SPACER) { return; }
            let (fg, bg) = palette.cell(v.cell, overrides);
            let wide = flags.contains(Flags::WIDE_CHAR);
            let color = if v.selected { palette.selection } else { bg };
            if color != default {
                let width = if wide { 2 } else { 1 };
                match &mut run {
                    Some((_, end, background)) if *end == v.col && *background == color => *end += width,
                    _ => {
                        if let Some((start, end, background)) = run { paint(start, end - start, background); }
                        run = Some((v.col, v.col + width, color));
                    }
                }
            }
            let c = v.cell.c;
            let marks = v.cell.zerowidth();
            let decorated = flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
            if !masked && !decorated && c == ' ' && marks.is_none() { return; }
            if let Some(marks) = marks {
                self.marks.extend_from_slice(marks);
                self.mark_ends.push(self.marks.len());
            }
            let underline = if decorated { v.cell.underline_color().map(|color| palette.resolve(color, overrides)) } else { None };
            let two = wide || aster_gfx::icon_fit::is_icon(c) && terminal.blank_cell(line, v.col + 1);
            self.ink.push(Ink { col: v.col, c, flags, selected: v.selected, two, fg, bg, underline, has_marks: marks.is_some() });
        });
        if let Some((start, end, color)) = run { paint(start, end - start, color); }
    }
}

pub(crate) fn trim<T>(items: &mut Vec<T>, needed: usize) {
    if items.capacity() > needed.saturating_mul(2) { items.shrink_to(needed); }
}

#[cfg(test)]
#[path = "../test/pane_frame.rs"]
mod tests;
