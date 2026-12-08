use crate::input::{Key, Mods, MouseButton};
use crate::keymap::{parse_binding, Action, Chord};
use serde::{Deserialize, Serialize, Serializer};
use std::collections::{BTreeMap, HashSet};
use std::ops::Deref;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Gesture { DoubleClick, TripleClick, Drag }

impl Gesture {
    pub(crate) fn parse(text: &str) -> Option<(Self, MouseButton, &str)> {
        let (prefix, name) = text.rsplit_once(['+', '-'])?;
        let (mods, kind) = prefix.rsplit_once(['+', '-']).unwrap_or(("", prefix));
        let gesture = match kind.to_ascii_lowercase().as_str() {
            "doubleclick" => Self::DoubleClick, "tripleclick" => Self::TripleClick, "drag" => Self::Drag, _ => return None,
        };
        let name = name.to_ascii_lowercase();
        let button = match name.strip_prefix("mouse").unwrap_or(&name) {
            "left" => MouseButton::Left, "right" => MouseButton::Right, "middle" => MouseButton::Middle,
            "back" => MouseButton::Back, "forward" => MouseButton::Forward, _ => return None,
        };
        Some((gesture, button, mods))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hotkeys {
    bindings: BTreeMap<String, Vec<String>>,
    misplaced: Vec<(String, String)>,
    overrides: HashSet<(String, Vec<Chord>)>,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Entry {
    Simple(String),
    Detailed { binding: String, #[serde(rename = "mouse-reporting", default)] reporting: Option<Reporting> },
}

#[derive(Deserialize, Serialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Reporting { #[default] Respect, Override }

impl Deref for Hotkeys {
    type Target = BTreeMap<String, Vec<String>>;
    fn deref(&self) -> &Self::Target { &self.bindings }
}

impl Hotkeys {
    pub fn insert(&mut self, id: String, keys: Vec<String>) -> Option<Vec<String>> {
        self.misplaced.retain(|(owner, binding)| owner != &id || keys.contains(binding));
        self.overrides.retain(|(owner, seq)| owner != &id || keys.iter().any(|s| parse_binding(s).as_ref() == Some(seq)));
        self.bindings.insert(id, keys)
    }

    pub fn remove(&mut self, id: &str) -> Option<Vec<String>> {
        self.misplaced.retain(|(owner, _)| owner != id);
        self.overrides.retain(|(owner, _)| owner != id);
        self.bindings.remove(id)
    }

    pub(crate) fn misplaced_is_empty(&self) -> bool { self.misplaced.is_empty() }

    pub fn reporting_warnings(&self) -> impl Iterator<Item = String> + '_ {
        self.misplaced.iter().map(|(action, binding)| crate::i18n::tf("Mouse reporting applies only to pointer bindings ({action}, {binding})", &[("action", action), ("binding", binding)]))
    }

    pub(crate) fn overrides(&self, action: &Action, binding: &[Chord]) -> bool {
        !self.overrides.is_empty() && self.overrides.iter().any(|(id, seq)| seq == binding && Action::from_id(id).as_ref() == Some(action))
    }
}

impl<'de> Deserialize<'de> for Hotkeys {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let entries = BTreeMap::<String, Vec<Entry>>::deserialize(deserializer)?;
        let mut hotkeys = Self::default();
        for (id, entries) in entries {
            let mut keys = Vec::new();
            for entry in entries {
                match entry {
                    Entry::Simple(text) | Entry::Detailed { binding: text, reporting: None } => keys.push(text),
                    Entry::Detailed { binding, reporting: Some(reporting) } => {
                        let sequence = parse_binding(&binding).filter(|s| s.iter().any(|c| matches!(c.key, Key::Mouse(_) | Key::Gesture(_, _) | Key::Wheel(_))));
                        if let Some(seq) = sequence {
                            if reporting == Reporting::Override { hotkeys.overrides.insert((id.clone(), seq)); }
                        } else { hotkeys.misplaced.push((id.clone(), binding.clone())); }
                        keys.push(binding);
                    }
                }
            }
            hotkeys.bindings.insert(id, keys);
        }
        Ok(hotkeys)
    }
}

impl Serialize for Hotkeys {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.bindings.len()))?;
        for (id, keys) in &self.bindings {
            let entries: Vec<_> = keys.iter().map(|binding| {
                if self.overrides.iter().any(|(owner, seq)| owner == id && parse_binding(binding).as_ref() == Some(seq)) {
                    Entry::Detailed { binding: binding.clone(), reporting: Some(Reporting::Override) }
                } else { Entry::Simple(binding.clone()) }
            }).collect();
            map.serialize_entry(id, &entries)?;
        }
        map.end()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Press {
    pub pane: crate::panes::PaneId,
    pub button: MouseButton,
    pub start: (f32, f32),
    pub clicks: u8,
    pub mods: crate::input::Mods,
}

fn selection(action: &Action) -> Option<aster_vt::SelectionType> {
    use aster_vt::SelectionType::*;
    Some(match action {
        Action::SelectText => Simple, Action::SelectBlock => Block, Action::SelectWord => Semantic, Action::SelectLine => Lines,
        _ => return None,
    })
}

impl crate::app::App {
    pub(crate) fn click_input_cursor(&mut self, pane: crate::panes::PaneId, x: f32, y: f32) {
        let Some((_, rect)) = self.pane_at(x, y).filter(|(id, _)| *id == pane) else { return };
        let grid = crate::view::pane_inner_with(self.pane_terminal_rect(pane, rect), self.ui(), &self.config.terminal);
        if !grid.contains(x, y) { return; }
        let (row, column, side) = self.cell_at(pane, rect, x, y);
        let Some(p) = self.panes.get(&pane).filter(|p| p.exited.is_none() && !p.profile.viewer) else { return };
        let terminal = p.terminal.lock();
        let Some(delta) = terminal.input_cursor_delta(terminal.viewport_point(row, column), side).filter(|delta| *delta != 0) else { return };
        let mode = terminal.mode();
        drop(terminal);
        let key = if delta < 0 { Key::Left } else { Key::Right };
        let details = crate::keyboard_protocol::KeyDetails::default();
        let Some(mut press) = crate::keyboard_protocol::encode(key, Mods::NONE, mode, &details, false)
            .or_else(|| crate::keys::encode_key(key, Mods::NONE, mode)) else { return };
        if let Some(release) = crate::keyboard_protocol::encode(key, Mods::NONE, mode, &details, true) { press.bytes.extend(release.bytes); }
        self.write(pane, press.bytes.repeat(delta.unsigned_abs()));
    }

    pub(crate) fn pointer_binding_allowed(&self, chord: Chord, reporting: bool) -> bool {
        !reporting || chord.mods.shift || self.keymap.pointer_binding(chord).is_some_and(|(binding, action, _)| {
            self.config.hotkeys.overrides(action, binding)
        })
    }

    pub(crate) fn bound_drag(&self, press: &Press) -> Option<Action> {
        let chord = Chord { key: Key::Gesture(Gesture::Drag, press.button), mods: press.mods };
        let (_, action, true) = self.keymap.pointer_binding(chord)? else { return None };
        if selection(action).is_none() && *action != Action::MoveWindow { return None; }
        let reporting = self.panes.get(&press.pane)?.terminal.lock().mode().intersects(aster_vt::TermMode::MOUSE_MODE);
        self.pointer_binding_allowed(chord, reporting).then(|| action.clone())
    }

    pub(crate) fn drag_binding(&mut self, press: Press, action: Action, x: f32, y: f32) {
        use crate::app::{Drag, Effect};
        if (x - press.start.0).abs().max((y - press.start.1).abs()) < 3.0 * self.ui() { return; }
        self.drag = Drag::None;
        self.reset_shortcut();
        if action == Action::MoveWindow { self.push(Effect::MoveWindow); return; }
        let Some(kind) = selection(&action) else { return };
        let Some((_, rect)) = self.layout.panes.iter().find(|(pane, _)| *pane == press.pane) else { return };
        let (row, col, side) = self.cell_at(press.pane, *rect, press.start.0, press.start.1);
        let Some(state) = self.panes.get(&press.pane) else { return };
        let mut terminal = state.terminal.lock();
        let point = terminal.viewport_point(row, col);
        terminal.start_selection(kind, point, side);
        drop(terminal);
        self.drag = Drag::Select { pane: press.pane, button: press.button, open_link: false, prompt_click: None, scroll: None };
        self.move_selection(press.pane, x, y);
        self.dirty = true;
    }

    pub(crate) fn pointer_or_cursor_selection(&mut self, action: &Action) {
        let Some(kind) = selection(action) else { return };
        let Some(pane) = self.focused_pane() else { return };
        let under_pointer = self.pane_at(self.mouse.0, self.mouse.1).filter(|(p, _)| *p == pane).map(|(_, rect)| self.cell_at(pane, rect, self.mouse.0, self.mouse.1));
        if let Some(state) = self.panes.get(&pane) {
            let mut term = state.terminal.lock();
            let cursor = term.cursor();
            let (line, col, _) = under_pointer.unwrap_or((cursor.line, cursor.col, aster_vt::Side::Left));
            let point = term.viewport_point(line, col);
            term.start_selection(kind, point, aster_vt::Side::Left);
            term.update_selection(point, aster_vt::Side::Right);
            if self.primary.enabled {
                if let Some(text) = self.selection_mask(&term).text(&term) { self.effects.push(crate::app::Effect::SetPrimarySelection(text)); }
            }
            self.dirty = true;
        }
    }
}

#[cfg(test)]
#[path = "../test/mouse_bindings.rs"]
mod tests;
