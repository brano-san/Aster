use crate::app::{App, Tab};
use crate::i18n::t;
use crate::overlay::{OverlayKind, Pick};
use crate::panes::PaneId;
use crate::session::{NodeState, PaneState};

const TAB: &str = "tab:";

#[cfg(test)]
thread_local! { static REFILTERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
const CLOSED_TAB: &str = "closed-tab:";

fn pane_at<'a>(node: &'a NodeState, index: &mut usize) -> Option<&'a PaneState> {
    match node {
        NodeState::Pane(pane) if *index == 0 => Some(pane),
        NodeState::Viewer { .. } if *index == 0 => None,
        NodeState::Viewer { .. } | NodeState::Pane(_) => {
            *index -= 1;
            None
        }
        NodeState::Split { a, b, .. } => pane_at(a, index).or_else(|| pane_at(b, index)),
    }
}

fn join_present(parts: &[&str], separator: &str) -> String {
    let mut out = String::with_capacity(parts.iter().map(|part| part.len() + separator.len()).sum());
    for part in parts.iter().filter(|part| !part.is_empty()) {
        if !out.is_empty() { out.push_str(separator); }
        out.push_str(part);
    }
    out
}

fn tab_source_label(title: &str, profile: &str, cwd: &str) -> String {
    join_present(&[title, profile, cwd], " ")
}

impl App {
    fn inactive_tabs(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter().enumerate().filter_map(|(i, tab)| (i != self.active).then_some(tab))
    }

    pub(crate) fn tab_picks(&self) -> Vec<Pick> {
        let mut tabs: Vec<_> = self.inactive_tabs().collect();
        let rank = self.mru.ranks();
        tabs.sort_by_cached_key(|tab| rank(tab.key));
        tabs.into_iter().map(|tab| self.tab_pick(tab)).collect()
    }

    fn tab_pick(&self, tab: &Tab) -> Pick {
        let label = self.title_for_tab(tab);
        let (hint, source_label) = match self.panes.get(&tab.focus) {
            Some(pane) => {
                let terminal = pane.terminal.lock();
                let cwd = terminal.reported_cwd().or(pane.folder.cached()).or_else(|| terminal.cwd()).or_else(|| {
                    pane.pending.as_ref().and_then(|launch| launch.cwd.as_deref())
                }).unwrap_or_default();
                let profile = pane.profile.name.as_str();
                (join_present(&[profile, cwd], " · "), tab_source_label(&label, profile, cwd))
            }
            None => (String::new(), tab_source_label(&label, "", "")),
        };
        Pick { label, source_label, hint, value: format!("{TAB}{}", tab.key), ..Pick::default() }
    }

    pub(crate) fn push_closed_tab(&mut self, state: crate::session::TabState) {
        if self.closed_tabs.len() >= crate::app::CLOSED_TABS { self.closed_tabs.remove(0); }
        self.closed_tabs.push(state);
        let Some(overlay) = self.overlay.as_mut().filter(|o| matches!(o.kind, OverlayKind::Commands | OverlayKind::Tabs)) else { return };
        for pick in &mut overlay.items {
            if let Some(index) = pick.value.strip_prefix(CLOSED_TAB).and_then(|v| v.parse::<usize>().ok()) {
                pick.value = format!("{CLOSED_TAB}{}", index.saturating_add(1));
            }
        }
    }

    pub(crate) fn closed_tab_picks(&self) -> impl Iterator<Item = Pick> + '_ {
        self.closed_tabs.iter().rev().enumerate().map(|(index, tab)| {
            let mut focus = tab.focus;
            let pane = pane_at(&tab.root, &mut focus).or_else(|| pane_at(&tab.root, &mut 0));
            let (profile, cwd) = pane.map_or(("", ""), |pane| {
                (pane.profile.name.as_str(), pane.cwd.as_deref().or(pane.profile.cwd.as_deref()).unwrap_or_default())
            });
            let label = tab.title.as_deref().filter(|title| !title.is_empty()).unwrap_or(profile).to_owned();
            let source_label = tab_source_label(&label, profile, cwd);
            let hint = join_present(&[t("Reopen closed tab"), cwd], " · ");
            Pick { label, source_label, hint, value: format!("{CLOSED_TAB}{index}"), ..Pick::default() }
        })
    }

    pub(crate) fn choose_tab_pick(&mut self, value: &str) -> bool {
        if let Some(index) = value.strip_prefix(CLOSED_TAB) {
            if let Ok(index) = index.parse() {
                self.reopen_closed_tab(index);
            }
            return true;
        }
        let Some(key) = value.strip_prefix(TAB) else { return false };
        if let Ok(key) = key.parse::<u64>() {
            if let Some(index) = self.tabs.iter().position(|tab| tab.key == key) {
                self.activate(index);
            }
        }
        true
    }

    pub(crate) fn start_tab_pick_probe(&self) {
        for tab in self.inactive_tabs() { self.folder_lookup(tab.focus); }
    }

    pub(crate) fn update_tab_picks(&mut self, panes: &[PaneId]) {
        if !self.overlay.as_ref().is_some_and(|o| matches!(o.kind, OverlayKind::Commands | OverlayKind::Tabs)) { return; }
        let affected: std::collections::HashSet<_> = panes.iter().copied().collect();
        let mut updates: std::collections::HashMap<_, _> = self.inactive_tabs()
            .filter(|tab| affected.contains(&tab.focus)).map(|tab| (tab.key, self.tab_pick(tab))).collect();
        if updates.is_empty() { return; }
        let overlay = self.overlay.as_mut().unwrap();
        let selected = overlay.selected_value().filter(|_| !overlay.on_fallback_row());
        let mut changed = false;
        for pick in &mut overlay.items {
            let Some(key) = pick.value.strip_prefix(TAB).and_then(|v| v.parse::<u64>().ok()) else { continue };
            if let Some(update) = updates.remove(&key).filter(|update| update != pick) {
                *pick = update;
                changed = true;
            }
        }
        if changed {
            #[cfg(test)]
            REFILTERS.with(|n| n.set(n.get() + 1));
            overlay.refresh_filter();
            if let Some(index) = overlay.shown.iter().position(|(i, _)| Some(&overlay.items[*i].value) == selected.as_ref()) {
                overlay.select(index);
            }
        }
    }
}

#[cfg(test)]
#[path = "../test/tab_picks.rs"]
mod tests;
