use crate::app::{App, TOAST};
use crate::i18n::{t, tf};
use crate::notices::Toast;
use crate::overlay::{OverlayKind, Pick};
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
    pub tabs: Vec<SnapshotTab>,
}

impl App {
    pub(crate) fn ask_snapshot_name(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        self.open_overlay(OverlayKind::SnapshotName);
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
        let mut config = self.config.clone();
        let base = format!("snapshot:{}", name.to_lowercase().replace(|c: char| !c.is_alphanumeric(), "-"));
        config.profiles.retain(|p| !(p.hidden && p.id.starts_with(&format!("{base}/"))));
        let roots: Vec<_> = self.tabs.iter().filter(|tab| tab.root.panes().iter().any(|id| self.panes.get(id).is_some_and(|p| !p.profile.private && !p.profile.hold))).map(|tab| (tab.root.clone(), tab.title.clone())).collect();
        let mut tabs = Vec::new();
        for (index, (root, title)) in roots.iter().enumerate() {
            if let Some(layout) = self.capture_layout(root, &format!("{base}/tab-{index}"), &mut config) {
                tabs.push(SnapshotTab { title: title.clone(), layout });
            }
        }
        if tabs.is_empty() {
            return;
        }
        let count = tabs.len();
        let snapshot = WindowSnapshot { name: name.to_owned(), tabs };
        match config.snapshots.iter_mut().find(|s| s.name.eq_ignore_ascii_case(name)) {
            Some(existing) => *existing = snapshot,
            None => config.snapshots.push(snapshot),
        }
        self.set_config(config);
        self.push_save_config();
        self.snapshot_notice(tf("Saved {count} tabs as \u{201c}{name}\u{201d}", &[("count", &count.to_string()), ("name", name)]));
    }

    pub(crate) fn snapshot_picks(&self) -> impl Iterator<Item = Pick> + '_ {
        self.config.snapshots.iter().enumerate().flat_map(|(index, s)| [
            Pick { label: tf("Open window snapshot {name}", &[("name", &s.name)]), source_label: format!("Open window snapshot {}", s.name), hint: tf("{count} tabs", &[("count", &s.tabs.len().to_string())]), value: format!("{OPEN}{index}"), ..Pick::default() },
            Pick { label: tf("Forget window snapshot {name}", &[("name", &s.name)]), source_label: format!("Forget window snapshot {}", s.name), value: format!("{FORGET}{index}"), ..Pick::default() },
        ])
    }

    pub(crate) fn choose_snapshot(&mut self, value: &str) -> bool {
        if let Some(index) = value.strip_prefix(OPEN).and_then(|i| i.parse::<usize>().ok()) {
            self.open_snapshot(index);
            true
        } else if let Some(index) = value.strip_prefix(FORGET).and_then(|i| i.parse::<usize>().ok()) {
            self.forget_snapshot(index);
            true
        } else {
            false
        }
    }

    pub(crate) fn open_snapshot(&mut self, index: usize) {
        let Some(snapshot) = self.config.snapshots.get(index).cloned() else { return };
        for tab in snapshot.tabs {
            let name = tab.title.clone().unwrap_or_else(|| snapshot.name.clone());
            let profile = Profile { id: format!("snapshot-tab:{index}"), name, layout: Some(tab.layout), ..Profile::default() };
            self.insert_profile_tab(profile, None);
            if let Some(title) = tab.title {
                self.tabs[self.active].title = Some(title);
            } else {
                self.tabs[self.active].title = None;
            }
        }
        self.dirty = true;
    }

    fn forget_snapshot(&mut self, index: usize) {
        if self.config.read_only() {
            return self.warn_read_only_config();
        }
        let mut config = self.config.clone();
        if index >= config.snapshots.len() {
            return;
        }
        let snapshot = config.snapshots.remove(index);
        let base = format!("snapshot:{}/", snapshot.name.to_lowercase().replace(|c: char| !c.is_alphanumeric(), "-"));
        config.profiles.retain(|p| !(p.hidden && p.id.starts_with(&base)));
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
