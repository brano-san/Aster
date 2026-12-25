use crate::app::{App, Effect, TOAST};
use crate::config::Config;
use crate::i18n::{t, tf, tn};
use crate::notices::Toast;
use crate::overlay::{OverlayKind, Pick, PickAction};
use crate::ui_target::Target;
use crate::profile::Profile;
use crate::session::ProfileLayout;
use serde::{Deserialize, Serialize};

pub(crate) const OPEN: &str = "snapshot-open:";
pub(crate) const FORGET: &str = "snapshot-forget:";
pub(crate) const MAX_NAME_CHARS: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct SnapshotTab {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub layout: ProfileLayout,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct WindowSnapshot {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<SnapshotTab>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<SnapshotWindow>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SnapshotWindow {
    pub tabs: Vec<SnapshotTab>,
}

fn snapshot_base(name: &str) -> String {
    use std::fmt::Write;
    let mut base = String::from("snapshot:v2:");
    for byte in name.bytes() { write!(base, "{:02x}", byte.to_ascii_lowercase()).unwrap(); }
    base
}

fn remove_unused_profiles(config: &mut Config, old: &WindowSnapshot) {
    use std::collections::HashSet;
    fn collect<'a>(layout: &'a ProfileLayout, ids: &mut HashSet<&'a str>) {
        match layout {
            ProfileLayout::Pane { profile, .. } => { ids.insert(profile); }
            ProfileLayout::Split { a, b, .. } => { collect(a, ids); collect(b, ids); }
        }
    }
    fn references<'a>(snapshot: &'a WindowSnapshot, ids: &mut HashSet<&'a str>) {
        for tab in snapshot.tabs.iter().chain(snapshot.windows.iter().flat_map(|w| &w.tabs)) {
            collect(&tab.layout, ids);
        }
    }
    let mut previous = HashSet::new();
    let mut current = HashSet::new();
    references(old, &mut previous);
    for snapshot in &config.snapshots { references(snapshot, &mut current); }
    for layout in config.profiles.iter().filter_map(|p| p.layout.as_ref()) { collect(layout, &mut current); }
    previous.retain(|id| !current.contains(id));
    config.profiles.retain(|p| !(p.hidden && p.id.starts_with("snapshot:") && previous.contains(p.id.as_str())));
}

impl App {
    pub(crate) fn ask_snapshot_name(&mut self, all: bool) {
        if !all && self.tabs.is_empty() {
            return;
        }
        self.open_overlay(if all { OverlayKind::AllWindowsSnapshotName } else { OverlayKind::SnapshotName });
    }

    pub(crate) fn save_snapshot(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        if self.config.read_only() {
            return self.warn_read_only_config();
        }
        self.overlay = None;
        let (config, snapshot) = self.build_window_snapshot(name, None);
        if !snapshot.tabs.is_empty() { self.store_snapshot(config, snapshot); }
    }

    pub fn build_window_snapshot(&self, name: &str, others: Option<Vec<&App>>) -> (Config, WindowSnapshot) {
        let mut config = self.config.clone();
        let base = snapshot_base(name);
        let mut snapshot = WindowSnapshot { name: name.to_owned(), tabs: Vec::new(), windows: Vec::new() };
        if let Some(others) = others {
            for (i, app) in std::iter::once(self).chain(others).enumerate() {
                let tabs = app.snapshot_tabs(app.tabs.iter(), &format!("{base}/window-{i}"), &mut config);
                if !tabs.is_empty() { snapshot.windows.push(SnapshotWindow { tabs }); }
            }
        } else {
            snapshot.tabs = self.snapshot_tabs(self.tabs.iter(), &base, &mut config);
        }
        (config, snapshot)
    }

    pub(crate) fn public_layout(&self, node: &crate::panes::Node) -> Option<crate::panes::Node> {
        let mut root = node.clone();
        for id in node.panes() {
            if !self.panes.get(&id).is_some_and(|p| !p.profile.private && !p.profile.hold) && !root.remove(id) { return None; }
        }
        Some(root)
    }

    fn snapshot_tabs<'a>(&self, tabs: impl Iterator<Item = &'a crate::app::Tab>, base: &str, config: &mut Config) -> Vec<SnapshotTab> {
        tabs.enumerate().filter_map(|(i, tab)| {
            let root = self.public_layout(&tab.root)?;
            let layout = self.capture_layout(&root, tab.focus, &format!("{base}/tab-{i}"), config)?;
            Some(SnapshotTab { title: tab.title.clone(), layout })
        }).collect()
    }

    pub fn store_snapshot(&mut self, config: Config, snapshot: WindowSnapshot) {
        let prefix = format!("{}/", snapshot_base(&snapshot.name));
        let hidden = config.profiles.into_iter().filter(|p| p.hidden && p.id.starts_with(&prefix) && !self.config.profiles.iter().any(|old| old.id == p.id)).collect();
        self.queue_folder_action(crate::folder_saves::Action::Snapshot(snapshot, hidden));
    }

    pub(crate) fn finish_snapshot(&mut self, mut snapshot: WindowSnapshot, mut hidden: Vec<Profile>) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        let mut config = self.config.clone();
        let tabs = snapshot.tabs.iter_mut().chain(snapshot.windows.iter_mut().flat_map(|w| &mut w.tabs));
        crate::folder_saves::reserve_hidden_ids(&self.profiles, &mut hidden, tabs.map(|tab| &mut tab.layout));
        config.profiles.extend(hidden);
        let name = snapshot.name.clone();
        let count = snapshot.tabs.len() + snapshot.windows.iter().map(|w| w.tabs.len()).sum::<usize>();
        if count == 0 || name.trim().is_empty() { return; }
        match config.snapshots.iter_mut().find(|s| s.name.eq_ignore_ascii_case(&name)) {
            Some(existing) => {
                let old = std::mem::replace(existing, snapshot);
                remove_unused_profiles(&mut config, &old);
            }
            None => config.snapshots.push(snapshot),
        }
        self.set_config(config);
        self.push_save_config();
        self.snapshot_notice(tn("Saved {n} tab as \u{201c}{name}\u{201d}|Saved {n} tabs as \u{201c}{name}\u{201d}", count as u64).replace("{name}", &name));
    }

    pub(crate) fn snapshot_picks(&self) -> impl Iterator<Item = Pick> + '_ {
        self.config.snapshots.iter().enumerate().flat_map(|(index, s)| [
            Pick { label: tf("Open window snapshot {name}", &[("name", &s.name)]), source_label: format!("Open window snapshot {}", s.name), hint: tn("{n} tab|{n} tabs", (s.tabs.len() + s.windows.iter().map(|w| w.tabs.len()).sum::<usize>()) as u64), value: format!("{OPEN}{index}"), action: PickAction::OpenSnapshot(Target { id: s.name.clone(), revision: self.snapshot_revision }), ..Pick::default() },
            Pick { label: tf("Forget window snapshot {name}", &[("name", &s.name)]), source_label: format!("Forget window snapshot {}", s.name), value: format!("{FORGET}{index}"), action: PickAction::ForgetSnapshot(Target { id: s.name.clone(), revision: self.snapshot_revision }), ..Pick::default() },
        ])
    }

    pub(crate) fn choose_snapshot(&mut self, target: Target<String>, forget: bool) {
        self.overlay = None;
        self.dirty = true;
        let mut matches = self.config.snapshots.iter().enumerate().filter(|(_, s)| s.name.eq_ignore_ascii_case(&target.id));
        let Some((index, _)) = matches.next().filter(|_| matches.next().is_none() && target.resolve(&self.snapshot_revision).is_some()) else {
            return self.output_notice(t("Snapshot changed or ambiguous. Select again."));
        };
        if forget { self.forget_snapshot(index); } else { self.open_snapshot(index); }
    }

    pub(crate) fn open_snapshot(&mut self, index: usize) {
        let Some(snapshot) = self.config.snapshots.get(index).cloned() else { return };
        if snapshot.windows.is_empty() {
            self.open_snapshot_tabs(&snapshot.name, snapshot.tabs);
        } else {
            for window in snapshot.windows {
                self.push(Effect::OpenSnapshotWindow(snapshot.name.clone(), window));
            }
        }
    }

    pub fn open_snapshot_tabs(&mut self, name: &str, tabs: Vec<SnapshotTab>) {
        for tab in tabs {
            let profile = Profile { id: "snapshot-tab".into(), name: tab.title.clone().unwrap_or_else(|| name.to_owned()), layout: Some(tab.layout), ..Profile::default() };
            if let Some(inserted) = self.insert_tab_in_folder(profile, None, None) {
                inserted.title = tab.title;
            }
        }
        if self.tabs.is_empty() { self.open_default_tab(); }
        self.dirty = true;
    }

    pub(crate) fn forget_snapshot(&mut self, index: usize) {
        if self.config.read_only() {
            return self.warn_read_only_config();
        }
        let mut config = self.config.clone();
        if index >= config.snapshots.len() {
            return;
        }
        let snapshot = config.snapshots.remove(index);
        remove_unused_profiles(&mut config, &snapshot);
        self.set_config(config);
        self.push_save_config();
    }

    fn snapshot_notice(&mut self, message: String) {
        self.tab_toast = Some(Toast::new(message, self.clock(), TOAST, false));
        self.dirty = true;
    }
}

pub(crate) fn name_placeholder() -> &'static str {
    t("Enter a name for the window snapshot")
}

#[cfg(test)]
#[path = "../test/snapshots.rs"]
mod tests;
