use crate::app::App;
use crate::i18n::{t, tf};
use crate::overlay::{Overlay, OverlayKind, Pick};
use crate::panes::PaneId;
use std::collections::{HashMap, VecDeque};
use std::time::Duration;

pub(crate) const OPEN: &str = "\0group:";

#[derive(Default)]
pub(crate) struct Batch {
    queue: VecDeque<String>,
    pending: HashMap<PaneId, String>,
    failures: Vec<String>,
}

impl App {
    pub(crate) fn profile_group_key(&self, id: &str) -> Option<&str> {
        let name = self.profiles.iter().find(|p| p.id == id)?.group.as_deref()?.trim();
        Some(self.config.groups.iter().find(|g| g.name == name && !g.id.is_empty()).map_or(name, |g| g.id.as_str()))
    }

    pub(crate) fn request_profile_group(&mut self, key: &str) {
        let ids: Vec<_> = self.profiles.iter().filter(|p| {
            self.config.profile_in_picker(p) && p.group.as_deref().is_some_and(|name| {
                name.trim() == key || crate::profile::group_chain(name.trim(), &self.config).iter().any(|g| g.id == key || g.name == key)
            })
        }).map(|p| p.id.clone()).collect();
        if ids.len() <= 3 {
            self.launch_group(ids);
            return;
        }
        let mut overlay = Overlay::new(OverlayKind::OpenGroup, vec![
            Pick { label: t("Cancel").into(), value: "cancel".into(), ..Pick::default() },
            Pick { label: t("Open all").into(), value: "open".into(), ..Pick::default() },
        ]).opened(self.clock());
        overlay.question = Some(tf("Open {count} profiles?", &[("count", &ids.len().to_string())]));
        overlay.group_members = ids;
        self.overlay = Some(overlay);
        self.dirty = true;
    }

    pub(crate) fn launch_group(&mut self, ids: Vec<String>) {
        self.group_launches.push(Batch { queue: ids.into(), ..Batch::default() });
        self.advance_groups();
    }

    pub(crate) fn advance_groups(&mut self) {
        if self.group_launches.is_empty() { return; }
        while self.overlay.is_none() {
            let Some(index) = self.group_launches.iter().position(|b| !b.queue.is_empty()) else { break };
            let id = self.group_launches[index].queue.pop_front().unwrap();
            let Some(profile) = self.profiles.iter().find(|p| p.id == id && self.config.profile_in_picker(p)).cloned() else {
                self.group_launches[index].failures.push(id);
                continue;
            };
            let name = profile.name.clone();
            let before = self.tabs.len();
            self.note_recent(&id);
            self.open_tab(profile);
            let batch = &mut self.group_launches[index];
            if self.tabs.len() == before {
                if self.overlay.is_none() { batch.failures.push(name); }
                continue;
            }
            for pane in self.tabs[self.active].root.panes() {
                batch.pending.insert(pane, name.clone());
                self.background_launches.push(pane);
            }
        }
        self.finish_groups();
    }

    pub fn group_result(&mut self, pane: PaneId, success: bool) {
        for batch in &mut self.group_launches {
            if let Some(name) = batch.pending.remove(&pane) {
                if !success && !batch.failures.contains(&name) { batch.failures.push(name); }
                self.finish_groups();
                return;
            }
        }
    }

    fn finish_groups(&mut self) {
        while let Some(i) = self.group_launches.iter().position(|b| b.pending.is_empty() && b.queue.is_empty()) {
            let batch = self.group_launches.remove(i);
            if !batch.failures.is_empty() {
                self.toast(tf("Failed to open profiles: {names}", &[("names", &batch.failures.join(", "))]), Duration::from_secs(5));
            }
        }
    }
}

#[cfg(test)]
#[path = "../test/profile_group.rs"]
mod tests;
