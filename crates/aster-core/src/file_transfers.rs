use crate::files::Transfer;
use crate::panes::PaneId;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct Transfers {
    rows: BTreeMap<u64, Transfer>,
    running: BTreeMap<PaneId, BTreeSet<u64>>,
    history: BTreeSet<u64>,
}

impl Transfers {
    pub fn iter(&self) -> std::collections::btree_map::Values<'_, u64, Transfer> { self.rows.values() }
    pub fn iter_mut(&mut self) -> std::collections::btree_map::ValuesMut<'_, u64, Transfer> { self.rows.values_mut() }
    pub fn len(&self) -> usize { self.rows.len() }
    pub fn is_empty(&self) -> bool { self.rows.is_empty() }
    pub fn get(&self, id: u64) -> Option<&Transfer> { self.rows.get(&id) }
    pub fn get_mut(&mut self, id: u64) -> Option<&mut Transfer> { self.rows.get_mut(&id) }

    pub fn first_active(&self, includes: impl Fn(PaneId) -> bool) -> Option<&Transfer> {
        let id = self.running.iter().filter(|(pane, _)| includes(**pane)).filter_map(|(_, ids)| ids.first()).min()?;
        self.rows.get(id)
    }

    pub fn push(&mut self, row: Transfer) {
        let id = row.id;
        self.running.entry(row.pane).or_default().insert(id);
        let done = !row.active();
        self.rows.insert(id, row);
        if done { self.finish(id); }
    }

    pub fn finish(&mut self, id: u64) {
        let Some(row) = self.get(id).filter(|r| !r.active()) else { return };
        let pane = row.pane;
        if let Some(active) = self.running.get_mut(&pane) {
            active.remove(&id);
            if active.is_empty() { self.running.remove(&pane); }
        }
        self.history.insert(id);
        if self.history.len() > 100 {
            let oldest = self.history.pop_first().unwrap();
            self.rows.remove(&oldest);
        }
    }

    pub fn dismiss(&mut self, id: u64) {
        if self.history.remove(&id) { self.rows.remove(&id); }
    }

    pub fn clear_history(&mut self, pane: PaneId) {
        self.history.retain(|id| {
            if self.rows[id].pane != pane { return true; }
            self.rows.remove(id);
            false
        });
    }

    pub fn move_to(&mut self, pane: PaneId, dest: &mut Self) {
        let active = self.running.remove(&pane).unwrap_or_default();
        let finished: Vec<_> = self.history.iter().copied().filter(|id| self.rows[id].pane == pane).collect();
        for id in active.into_iter().chain(finished) {
            self.history.remove(&id);
            dest.push(self.rows.remove(&id).unwrap());
        }
    }
}
