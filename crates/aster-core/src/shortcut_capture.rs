use crate::input::{Key, Mods};
use crate::keymap::{Action, Binding, Chord};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Target {
    Replace,
    Add,
    Chip(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Capture {
    pub action: Action,
    pub target: Target,
    pub chords: Binding,
    pub deadline: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Outcome {
    Continue,
    Cancel,
    Save,
}

impl Capture {
    pub fn new(action: Action, target: Target) -> Self {
        Self { action, target, chords: Vec::new(), deadline: None }
    }

    pub fn press(&mut self, chord: Chord, now: Instant) -> Outcome {
        if chord.key == Key::Escape && chord.mods == Mods::NONE { return Outcome::Cancel; }
        if chord.key == Key::Other { return Outcome::Continue; }
        if chord.key == Key::Enter && chord.mods == Mods::NONE {
            if self.chords.is_empty() { self.chords.push(chord); }
            return Outcome::Save;
        }
        self.chords.push(chord);
        self.deadline = Some(now + Duration::from_secs(1));
        Outcome::Continue
    }
}
