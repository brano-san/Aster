use crate::app::App;
use crate::input::Key;
use crate::keymap::{Chord, Outcome};
use aster_gfx::render::Rect;
use std::time::{Duration, Instant};

const DELAY: Duration = Duration::from_millis(400);
const MAX_ROWS: usize = 8;
const EDGE: f32 = 14.0;
const PAD_X: f32 = 14.0;
const PAD_Y: f32 = 8.0;

#[derive(Default)]
pub(crate) enum ChordHint {
    #[default]
    Hidden,
    Waiting(Instant),
    Visible(Instant),
}

impl ChordHint {
    pub(crate) fn wait(&mut self, now: Instant) {
        *self = Self::Waiting(now + DELAY);
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        match *self {
            Self::Waiting(at) => Some(at),
            _ => None,
        }
    }

    pub(crate) fn opened_at(&self, now: Instant) -> Option<Instant> {
        match *self {
            Self::Waiting(at) | Self::Visible(at) if now >= at => Some(at),
            _ => None,
        }
    }

    pub(crate) fn reveal(&mut self, now: Instant) -> bool {
        let Some(at) = self.deadline().filter(|&at| now >= at) else { return false };
        *self = Self::Visible(at);
        true
    }

    fn hide(&mut self) -> bool {
        matches!(std::mem::take(self), Self::Visible(_))
    }
}

pub(crate) fn cancels(key: Key, pending: bool) -> bool {
    pending && key == Key::Escape
}

pub(crate) fn visible_rows(total: usize, capacity: usize) -> (usize, usize) {
    if total <= capacity {
        return (total, 0);
    }
    let shown = capacity.saturating_sub(1);
    (shown, total - shown)
}

pub(crate) fn row_capacity(content: Rect, s: f32, line_h: f32) -> usize {
    let inset = (EDGE * s).round() + (PAD_Y * s).round();
    (((content.h - 2.0 * inset) / line_h).floor() as usize).saturating_sub(2).min(MAX_ROWS)
}

pub(crate) fn geometry(content: Rect, s: f32, text_width: f32, line_h: f32, rows: usize) -> (Rect, Rect) {
    let edge = (EDGE * s).round();
    let pad_x = (PAD_X * s).round();
    let pad_y = (PAD_Y * s).round();
    let w = (text_width.ceil() + 2.0 * pad_x).min((content.w - 2.0 * edge).max(0.0));
    let h = (rows + 2) as f32 * line_h + 2.0 * pad_y;
    let frame = Rect::new((content.x + (content.w - w) / 2.0).round(), (content.bottom() - edge - h).round(), w, h);
    (frame, frame.inset(pad_x, pad_y))
}

impl App {
    pub(crate) fn press_chord(&mut self, chord: Chord) -> Outcome {
        let outcome = self.keymap.press(chord);
        self.dirty |= self.chord_hint.hide();
        if outcome == Outcome::Pending && self.terminal_has_focus() {
            let now = self.clock();
            self.chord_hint.wait(now);
            self.schedule_timer_at(now);
        }
        outcome
    }

    pub(crate) fn reset_shortcut(&mut self) {
        self.keymap.reset();
        self.dirty |= self.chord_hint.hide();
    }

    pub(crate) fn sync_chord_hint(&mut self) {
        if !matches!(self.chord_hint, ChordHint::Hidden)
            && (!self.terminal_has_focus() || self.vault_prompt.is_some() || self.ssh_forward_form.is_some() || self.ssh_auth_active() || self.mru.selection().is_some())
        {
            self.reset_shortcut();
        }
    }
}

#[cfg(test)]
#[path = "../test/chord_hint.rs"]
mod tests;
