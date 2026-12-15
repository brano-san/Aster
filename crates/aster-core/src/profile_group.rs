use crate::app::App;
use crate::i18n::{t, tf};
use crate::overlay::{Overlay, OverlayKind, Pick};
use crate::panes::PaneId;
use std::collections::{HashMap, VecDeque};
use std::time::Duration;
use std::sync::{Arc, OnceLock, Weak};

pub(crate) struct Report {
    result: Weak<OnceLock<bool>>,
    generation: u64,
    wake: crate::app::Wake,
}

impl Report {
    fn complete(&self, success: bool) {
        if let Some(result) = self.result.upgrade() {
            if result.set(success).is_ok() { (self.wake)(); }
        }
    }
}

impl Drop for Report {
    fn drop(&mut self) { self.complete(true); }
}

pub(crate) const OPEN: &str = "\0group:";

#[derive(Default)]
pub(crate) struct Batch {
    queue: VecDeque<String>,
    pending: HashMap<PaneId, String>,
    moved: HashMap<PaneId, Arc<OnceLock<bool>>>,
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
            }
        }
        self.finish_groups();
    }

    pub(crate) fn move_group_launch(&mut self, id: PaneId, item: &mut crate::app::Pane) {
        if item.group_report.is_some() { return; }
        if let Some(batch) = self.group_launches.iter_mut().find(|batch| batch.pending.contains_key(&id)) {
            let result = batch.moved.entry(id).or_default();
            item.group_report = Some(Box::new(Report {
                result: Arc::downgrade(result), generation: item.generation, wake: self.wake.clone(),
            }));
        }
    }

    pub(crate) fn poll_group_results(&mut self) {
        let mut ready = Vec::new();
        for batch in &self.group_launches {
            for (&pane, result) in &batch.moved {
                if let Some(&success) = result.get() { ready.push((pane, success)); }
            }
        }
        for (pane, success) in ready { self.group_result(pane, success); }
    }

    pub fn group_result(&mut self, pane: PaneId, success: bool) {
        if let Some(item) = self.panes.get_mut(&pane) {
            if let Some(report) = item.group_report.take() {
                report.complete(report.generation == item.generation && success);
            }
        }
        for batch in &mut self.group_launches {
            if let Some(name) = batch.pending.remove(&pane) {
                let success = batch.moved.remove(&pane).and_then(|result| result.get().copied()).unwrap_or(success);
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
