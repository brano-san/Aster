use crate::input::{Key, Mods};
use crate::keymap::{Action, Binding, Chord};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Target {
    Replace,
    Add,
    Chip(crate::ui_target::Target<usize, Binding>),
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

pub(crate) fn capture_text(binding: &Binding) -> Option<String> {
    let text = crate::keymap::format_binding(binding);
    (crate::keymap::parse_binding(&text).as_ref() == Some(binding)).then_some(text)
}

impl Target {
    pub fn updated(self, current: &[Binding], chords: &Binding) -> Option<Vec<Binding>> {
        let mut bindings = current.to_vec();
        match self {
            Self::Replace => return Some(vec![chords.clone()]),
            Self::Add => {
                if !bindings.contains(chords) { bindings.push(chords.clone()); }
            }
            Self::Chip(target) => {
                let index = *target.resolve(current.get(target.id)?)?;
                bindings[index].clone_from(chords);
                let mut seen = std::collections::HashSet::new();
                bindings.retain(|b| seen.insert(b.clone()));
            }
        }
        Some(bindings)
    }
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
