use crate::app::App;
use crate::panes::{Node, PaneId};

impl Node {
    fn toggle_parent_stack(&mut self, pane: PaneId) -> bool {
        let Self::Split { a, b, expanded, .. } = self else { return false };
        if expanded.is_some() && (a.contains(pane) || b.contains(pane)) {
            *expanded = None;
            return true;
        }
        if **a == Node::Leaf(pane) || **b == Node::Leaf(pane) {
            *expanded = Some(pane);
            return true;
        }
        a.toggle_parent_stack(pane) || b.toggle_parent_stack(pane)
    }

    pub(crate) fn reveal_stack(&mut self, pane: PaneId) -> bool {
        self.reveal_path(pane).unwrap_or(false)
    }

    fn reveal_path(&mut self, pane: PaneId) -> Option<bool> {
        #[cfg(test)]
        VISITS.set(VISITS.get() + 1);
        match self {
            Self::Leaf(id) => (*id == pane).then_some(false),
            Self::Split { a, b, expanded, .. } => {
                let changed = a.reveal_path(pane).or_else(|| b.reveal_path(pane))?;
                if expanded.is_some_and(|id| id != pane) {
                    *expanded = Some(pane);
                    Some(true)
                } else { Some(changed) }
            }
        }
    }

    fn stack_neighbor(&self, pane: PaneId, delta: isize) -> Option<PaneId> {
        let Node::Split { a, b, expanded, .. } = self else { return None };
        if expanded.is_some() {
            let panes = self.panes();
            let at = panes.iter().position(|&id| id == pane)?;
            return Some(panes[(at as isize + delta).rem_euclid(panes.len() as isize) as usize]);
        }
        a.stack_neighbor(pane, delta).or_else(|| b.stack_neighbor(pane, delta))
    }
}

impl App {
    pub(crate) fn toggle_stack(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            if tab.root.toggle_parent_stack(tab.focus) { tab.zoomed = None; self.dirty = true; }
        }
    }

    pub(crate) fn stack_arrow(&mut self, key: crate::input::Key, mods: crate::input::Mods) -> bool {
        use crate::keymap::{Action, Chord};
        let up = key == crate::input::Key::Up;
        let action = if up { Action::StackPrevious } else { Action::StackNext };
        let direction = if up { Action::PaneNavUp } else { Action::PaneNavDown };
        let chord = Chord { key, mods };
        if self.config.hotkeys.contains_key(&action.id()) || self.keymap.is_pending() { return false; }
        if self.keymap.accepts(chord) && !self.keymap.bindings_of(&direction).any(|binding| binding.as_slice() == [chord]) { return false; }
        self.step_stack(if up { -1 } else { 1 })
    }

    pub(crate) fn stack_step(&self, delta: isize) -> Option<PaneId> {
        self.tabs.get(self.active).and_then(|t| t.root.stack_neighbor(t.focus, delta))
    }

    pub(crate) fn step_stack(&mut self, delta: isize) -> bool {
        let Some(next) = self.stack_step(delta) else { return false };
        self.focus_pane(next);
        true
    }
}

#[cfg(test)]
thread_local! { static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
#[path = "../test/stacked.rs"]
mod tests;
