use crate::app::App;
use crate::input::{Key, Mods};
use crate::keymap::{Action, Chord, Keymap, Outcome};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct KeyTable {
    pub timeout_ms: u64,
    pub one_shot: bool,
    #[serde(flatten)]
    pub bindings: crate::mouse_bindings::Hotkeys,
}

pub(crate) fn table_binding(text: &str) -> Option<crate::keymap::Binding> {
    crate::keymap::parse_binding(text).filter(|keys| keys.iter().all(|step|
        !matches!(step.key, Key::Escape | Key::ModifiersOnly | Key::Gesture(..) | Key::Mouse(_) | Key::Wheel(_))))
}

impl KeyTable {
    pub fn invalid(&self) -> impl Iterator<Item = &str> {
        self.bindings.iter().filter(|(action, bindings)| Action::from_id(action).is_none() ||
            bindings.iter().any(|binding| table_binding(binding).is_none())).map(|(id, _)| id.as_str())
    }
}

pub(crate) struct ActiveTable {
    pub name: String,
    pub deadline: Option<Instant>,
    map: Keymap,
    one_shot: bool,
}

impl App {
    pub(crate) fn activate_key_table(&mut self, name: String) {
        let Some(table) = self.config.key_tables.get(&name) else { return };
        let deadline = (table.timeout_ms != 0).then(|| self.clock().checked_add(Duration::from_millis(table.timeout_ms))).flatten();
        self.key_table = Some(ActiveTable { name, deadline, map: Keymap::table(&table.bindings), one_shot: table.one_shot });
        self.reset_shortcut();
        self.dirty = true;
        self.schedule_timer();
    }

    pub(crate) fn expire_table(&mut self, now: Instant) {
        if self.key_table.as_ref().and_then(|t| t.deadline).is_some_and(|end| now >= end) {
            self.key_table = None;
            self.dirty = true;
        }
    }

    pub(crate) fn table_key(&mut self, key: Key, mods: Mods) -> bool {
        if self.key_table.is_none() { return false; }
        self.expire_table(self.clock());
        let Some(table) = &mut self.key_table else { return false };
        if key == Key::Escape {
            self.key_table = None;
        } else if let Outcome::Action(action) = table.map.table_press(Chord { key, mods }, table.one_shot) {
            if table.one_shot { self.key_table = None; }
            self.run_shortcut(action, mods);
        }
        self.dirty = true;
        true
    }
}

#[cfg(test)]
#[path = "../test/key_tables.rs"]
mod tests;
