use std::time::Instant;

use crate::input::Key;
use crate::motion::{SLIDE, Tween};

#[derive(Default)]
pub(crate) struct Lists {
    pub overlay: Scroll,
    pub settings: Scroll,
    pub sidebar: Scroll,
    pub files: Scroll,
    pub snippets: RowScroll,
    pub workspaces: RowScroll,
}

#[derive(Default)]
pub(crate) struct RowScroll(f32);

impl RowScroll {
    pub fn wheel(&mut self, position: &mut usize, max: usize, delta: f32, precise: bool) -> bool {
        let amount = if precise { self.0 - delta } else { (-delta).round() };
        let next = (*position).min(max).saturating_add_signed(amount as isize).min(max);
        self.0 = if !amount.is_finite() || next == 0 && amount < 0.0 || next == max && amount > 0.0 { 0.0 } else { amount.fract() };
        std::mem::replace(position, next) != next
    }
}

pub(crate) struct Scroll(Tween, Option<(f32, f32, Instant)>);

impl Default for Scroll {
    fn default() -> Self {
        Self(Tween::at(0.0), None)
    }
}

impl Scroll {
    pub fn wheel(&mut self, previous: f32, max: f32, steps: f32, pixels: Option<f32>, animate: bool, now: Instant) -> f32 {
        let target = if let Some(pixels) = pixels {
            self.visible(previous, now) - pixels
        } else {
            previous - steps
        }.clamp(0.0, max);
        let frame = self.last_frame(previous);
        self.retarget(previous, target, animate && pixels.is_none(), now);
        self.1 = frame;
        target
    }

    pub fn visible(&self, target: f32, now: Instant) -> f32 {
        if self.0.target() == target { self.0.value(now, SLIDE) } else { target }
    }

    pub fn presented(&self, target: f32, max: f32) -> f32 {
        self.last_frame(target).filter(|&(_, bound, _)| bound == max).map_or(target, |(position, _, _)| position)
    }

    pub fn last_frame(&self, target: f32) -> Option<(f32, f32, Instant)> {
        self.1.filter(|_| self.0.target() == target)
    }

    pub fn retarget(&mut self, previous: f32, target: f32, animate: bool, now: Instant) {
        if !animate || self.0.target() != previous { self.1 = None; }
        if self.0.target() != previous {
            self.0 = Tween::at(previous);
        }
        self.0.aim(target, animate, now, SLIDE);
    }

    pub fn sample(&mut self, target: f32, max: f32, animate: bool, now: Instant, motion: &mut bool) -> f32 {
        if self.0.target() == target {
            *motion |= self.0.aim(target, animate, now, SLIDE);
        } else {
            self.0 = Tween::at(target);
        }
        let position = self.0.value(now, SLIDE).clamp(0.0, max);
        self.1 = Some((position, max, now));
        position
    }
}

pub(crate) fn scroll_key(key: Key) -> bool {
    matches!(key, Key::Up | Key::Down | Key::Tab | Key::PageUp | Key::PageDown | Key::Home | Key::End)
}

#[cfg(test)]
#[path = "../test/list_motion.rs"]
mod tests;
