use super::*;
use alacritty_terminal::vte::ansi::Handler;
use std::{collections::VecDeque, mem::size_of, time::{Duration, Instant}};

const CAP: usize = 8 * 1024 * 1024;
const INTERVAL: Duration = Duration::from_millis(250);

#[derive(PartialEq)]
struct Pixel { c: char, fg: Color, bg: Color, flags: Flags, underline: Option<Color> }

#[derive(PartialEq)]
struct Image {
    size: Size,
    cursor: Cursor,
    cells: Box<[Pixel]>,
    combining: Box<[(usize, char)]>,
    colors: Box<[(usize, Rgb)]>,
}

impl Image {
    fn capture(t: &Terminal) -> Option<Self> {
        let count = t.size.cols.checked_mul(t.size.rows)?;
        let base = count.checked_mul(size_of::<Pixel>())?.checked_add(size_of::<(Instant, Image)>())?;
        if base > CAP { return None; }
        let colors: Box<[_]> = (0..=NamedColor::DimForeground as usize).filter_map(|i| Some((i, t.colors()[i]?))).collect();
        let extra = CAP.saturating_sub(base + std::mem::size_of_val(&*colors)) / size_of::<(usize, char)>();
        let mut cells = Vec::with_capacity(count);
        let mut combining = Vec::new();
        let mut oversized = false;
        t.visible(|v| {
            let c = v.cell;
            if c.flags.contains(crate::protected_output::PRIVATE) { oversized = true; return; }
            if let Some(chars) = c.zerowidth() {
                if chars.len() <= extra.saturating_sub(combining.len()) {
                    combining.extend(chars.iter().map(|&ch| (cells.len(), ch)));
                } else { oversized = true; }
            }
            cells.push(Pixel { c: c.c, fg: c.fg, bg: c.bg, flags: c.flags, underline: c.underline_color() });
        });
        if oversized { return None; }
        Some(Self { size: t.size, cursor: t.cursor(), cells: cells.into(), combining: combining.into(), colors })
    }

    fn bytes(&self) -> usize {
        size_of::<(Instant, Image)>() + std::mem::size_of_val(&*self.cells) + std::mem::size_of_val(&*self.combining) + std::mem::size_of_val(&*self.colors)
    }

    fn terminal(&self) -> Terminal {
        let mut t = Terminal::new(self.size, Options { scrollback: 0, cursor: self.cursor.shape, blink: false, ..Default::default() }, Arc::new(|_| {}));
        let point = |index: usize| Point::new(Line((index / self.size.cols) as i32), Column(index % self.size.cols));
        let grid = t.term.grid_mut();
        for (i, p) in self.cells.iter().enumerate() {
            let cell = &mut grid[point(i)];
            cell.c = p.c;
            cell.fg = p.fg;
            cell.bg = p.bg;
            cell.flags = p.flags;
            if p.underline.is_some() { cell.set_underline_color(p.underline); }
        }
        for &(i, c) in &self.combining { grid[point(i)].push_zerowidth(c); }
        grid.cursor.point = Point::new(Line(self.cursor.line as i32), Column(self.cursor.col));
        for &(i, rgb) in &self.colors { t.term.set_color(i, rgb); }
        t
    }
}

#[derive(Default)]
pub(crate) struct Ring {
    frames: VecDeque<(Instant, Image)>,
    epoch: Option<Instant>,
    checked: Option<(Instant, u64)>,
    bytes: usize,
}

impl Terminal {
    pub fn sample_rewind(&mut self, now: Instant) {
        if !self.mode().contains(TermMode::ALT_SCREEN) || self.rewind.checked.is_some_and(|(t, seq)| seq == self.seq || now.saturating_duration_since(t) < INTERVAL) { return; }
        self.rewind.checked = Some((now, self.seq));
        if let Some(secret) = &self.protected_output {
            let text = self.screen_text();
            if secret.clean_text(&text) != text { return; }
        }
        let Some(image) = Image::capture(self) else { return };
        let bytes = image.bytes();
        if bytes > CAP || self.rewind.frames.back().is_some_and(|(_, last)| last == &image) { return; }
        let ring = &mut self.rewind;
        while ring.frames.len() >= 50 || ring.bytes + bytes > CAP {
            ring.bytes -= ring.frames.pop_front().unwrap().1.bytes();
        }
        ring.epoch.get_or_insert(now);
        ring.frames.push_back((now, image));
        ring.bytes += bytes;
    }

    pub fn rewind_frame(&self, stamp: Option<Instant>, delta: isize) -> Option<(Instant, Terminal)> {
        let frames = &self.rewind.frames;
        let index = stamp.map_or_else(|| frames.len().saturating_sub(1), |time| frames.iter().position(|(t, _)| *t >= time).unwrap_or(frames.len().saturating_sub(1)));
        let (time, image) = frames.get(index.saturating_add_signed(delta).min(frames.len().saturating_sub(1)))?;
        Some((*time, image.terminal()))
    }

    pub fn rewind_epoch(&self) -> Option<Instant> { self.rewind.epoch }

    pub fn rewind_oldest(&self) -> Option<Instant> { self.rewind.frames.front().map(|(time, _)| *time) }
}

#[cfg(test)]
#[path = "../test/rewind.rs"]
mod tests;
