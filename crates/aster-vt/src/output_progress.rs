use crate::{Column, Flags, Listener, Progress, ProgressState};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::Term;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct OutputProgress {
    value: Option<Progress>,
    expires: Option<Instant>,
    explicit_until: Option<Instant>,
    after_held_text: bool,
    suffix: bool,
    detected_at: Option<crate::Point>,
}

impl OutputProgress {
    pub fn value(&self) -> Option<Progress> { self.value }
    pub fn deadline(&self) -> Option<Instant> { self.expires }

    pub fn expire(&mut self, now: Instant) -> bool {
        if self.expires.is_none_or(|end| now < end) { return false; }
        self.clear_detected();
        true
    }

    pub fn clear_detected(&mut self) {
        if self.expires.take().is_some() { self.value = None; }
        self.detected_at = None;
        self.suffix = false;
    }

    pub fn finish_chunk(&mut self, term: &Term<Listener>) {
        if let Some(point) = self.detected_at {
            let grid = term.grid();
            if grid.cursor.point.line != point.line || point.column.0 >= term.columns() || grid[point].c != '%' {
                self.clear_detected();
            }
        }
    }

    pub fn explicit(&mut self, value: Option<Progress>, now: Instant, text_held: bool) {
        self.clear_detected();
        self.value = value;
        self.explicit_until = Some(now + Duration::from_secs(15));
        self.after_held_text = text_held;
    }

    pub fn held_text_ended(&mut self) { self.after_held_text = false; }

    pub fn full_reset(&mut self) {
        if !self.after_held_text { *self = Self::default(); }
    }

    pub fn boundary(&mut self) { self.suffix = false; }

    pub fn input(&mut self, term: &Term<Listener>, c: char) {
        if self.suffix {
            if c.is_alphanumeric() || c == '_' { self.clear_detected(); }
            self.suffix = false;
        }
        if c != '%' { return; }
        let now = Instant::now();
        if self.explicit_until.is_some_and(|until| now < until) { return; }
        let grid = term.grid();
        let cursor = &grid.cursor;
        let mut line = cursor.point.line;
        let mut column = (cursor.point.column.0 + usize::from(cursor.input_needs_wrap)).saturating_sub(1);
        let point = crate::Point::new(line, Column(column));
        let mut tail = [0;48];
        let mut first = tail.len();
        loop {
            if column == 0 {
                if line <= term.topmost_line() || !grid[crate::Line(line.0 - 1)][term.last_column()].flags.contains(Flags::WRAPLINE) { break; }
                line.0 -= 1;
                column = term.columns();
            }
            column -= 1;
            let c = grid[line][Column(column)].c;
            if !c.is_alphanumeric() && !matches!(c, '_' | '.' | '-') { break; }
            if first == 0 || !c.is_ascii() { return; }
            first -= 1;
            tail[first] = c as u8;
        }
        if let Some(percent) = percentage(&tail[first..]) {
            self.detected_at = Some(point);
            self.value = Some(Progress { state: ProgressState::Normal, percent });
            self.expires = Some(now + Duration::from_secs(5));
            self.suffix = true;
        }
    }
}

fn percentage(bytes: &[u8]) -> Option<u8> {
    let text = std::str::from_utf8(bytes).ok()?;
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) if !fraction.is_empty() && fraction.bytes().all(|b| b.is_ascii_digit()) => (whole, fraction),
        Some(_) => return None,
        None => (text, ""),
    };
    if whole.len() > 3 || !whole.bytes().all(|b| b.is_ascii_digit()) { return None; }
    let value = whole.parse::<u8>().ok()?;
    if value > 100 || value == 100 && fraction.bytes().any(|b| b != b'0') { return None; }
    Some(value + u8::from(fraction.as_bytes().first().is_some_and(|b| *b >= b'5')))
}

#[cfg(test)]
#[path = "../test/output_progress.rs"]
mod tests;
