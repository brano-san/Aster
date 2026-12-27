use crate::app::{App, Effect, TOAST, Tab};
use crate::i18n::{t, tf};
use crate::session::WorkspaceInfo;
use crate::overlay::{OverlayKind, Pick};
use crate::panes::PaneId;

#[cfg(test)]
thread_local! { static SEARCH_LABELS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

static OFFERED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);

pub(crate) struct WorkspaceOffer {
    pane: PaneId,
    root: String,
    key: String,
    pub name: String,
    pub button: aster_gfx::render::Rect,
    pub until: Option<std::time::Instant>,
}

pub(crate) const MAX_NAME_CHARS: usize = 80;

#[derive(Default)]
pub(crate) struct Workspace {
    pub(crate) info: WorkspaceInfo,
    pub(crate) name: Option<String>,
    pub(crate) tabs: Vec<Tab>,
    pub(crate) active: usize,
    pub(crate) closed_tabs: Vec<crate::session::TabState>,
    pub(crate) mru: crate::tabs::MruTabs,
    pub(crate) last_tab: Option<PaneId>,
}

impl Tab {
    pub(crate) fn remove_leaf(&mut self, pane: PaneId) {
        let order = self.root.panes();
        let at = order.iter().position(|&id| id == pane).unwrap_or(0);
        self.root.remove(pane);
        if self.focus == pane {
            let rest = self.root.panes();
            self.focus = rest[at.saturating_sub(1).min(rest.len() - 1)];
        }
        if self.zoomed == Some(pane) {
            self.zoomed = None;
        }
    }
}

pub(crate) fn workspace_label(name: Option<&str>) -> &str {
    name.unwrap_or_else(|| t("Default workspace"))
}

fn visited_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn workspace_root_depth(cwd: &str, root: &str) -> Option<usize> {
    if root.is_empty() { return None; }
    let normalized = |s: &str| if cfg!(windows) { s.replace('/', "\\").to_lowercase() } else { s.to_owned() };
    let cwd = normalized(cwd);
    let root = normalized(root);
    let root = std::path::Path::new(&root);
    std::path::Path::new(&cwd).starts_with(root).then(|| root.components().count())
}

fn hue(color: u32) -> f32 {
    let [_, r, g, b] = color.to_be_bytes();
    let (r, g, b) = (r as f32, g as f32, b as f32);
    let max = r.max(g).max(b);
    let delta = max - r.min(g).min(b);
    if delta == 0.0 { return 0.0; }
    let sector = if max == r { (g - b) / delta } else if max == g { 2.0 + (b - r) / delta } else { 4.0 + (r - g) / delta };
    (sector * 60.0).rem_euclid(360.0)
}

fn workspace_color(used: &[u32]) -> u32 {
    let mut best = 0;
    let mut largest = -1.0;
    for candidate in crate::app::TAB_COLORS.iter().filter_map(|(_, hex)| u32::from_str_radix(hex.strip_prefix('#')?, 16).ok()) {
        let angle = hue(candidate);
        let distance = used.iter().map(|&other| {
            let difference = (angle - hue(other)).abs();
            difference.min(360.0 - difference)
        }).fold(360.0, f32::min);
        if distance > largest { best = candidate; largest = distance; }
    }
    best
}

impl App {
    pub(crate) fn set_first_workspace_folder(&mut self, pane: PaneId) {
        let first = self.tabs.is_empty() && self.workspace_info.root.is_none();
        if !first && self.workspaces.is_empty() { return; }
        let Some(p) = self.panes.get(&pane) else { return };
        if p.profile.private || !p.profile.is_local() || p.profile.is_wsl() || p.profile.viewer { return; }
        if p.folder.inherited.is_some() { self.workspace_dirs.insert(pane); return; }
        if let Some(cwd) = p.pending.as_ref().and_then(|p| p.cwd.clone()).or_else(|| p.profile.cwd.clone()) {
            if first { self.workspace_info.root = Some(cwd.clone()); }
            self.push(Effect::WorkspaceRoot(pane, cwd));
        } else { self.workspace_dirs.insert(pane); }
    }

    pub(crate) fn poll_new_workspace_folders(&mut self) {
        for pane in std::mem::take(&mut self.workspace_dirs) {
            let Some(p) = self.panes.get(&pane).filter(|p| p.exited.is_none()) else { continue };
            if p.folder.inherited.is_some() || self.folder_is_elsewhere(pane) { self.workspace_dirs.insert(pane); continue; }
            let cwd = p.known_folder().or_else(|| p.profile.cwd.clone());
            if let Some(cwd) = cwd {
                self.workspace_folder_found(pane, &cwd);
                if !crate::git_status::is_network_path(&cwd) { self.push(Effect::WorkspaceRoot(pane, cwd)); }
            } else {
                self.observe_folder(pane);
                self.workspace_dirs.insert(pane);
            }
        }
    }

    pub fn workspace_folder_found(&mut self, pane: PaneId, cwd: &str) {
        self.workspace_dirs.remove(&pane);
        for (info, tabs) in std::iter::once((&mut self.workspace_info, &self.tabs)).chain(self.workspaces.iter_mut().map(|w| (&mut w.info, &w.tabs))) {
            if info.root.is_none() && tabs.first().is_some_and(|t| t.root.contains(pane)) { info.root = Some(cwd.to_owned()); }
        }
    }

    pub fn workspace_root_resolved(&mut self, pane: PaneId, cwd: &str, root: &str) {
        for info in self.workspaces.iter_mut().map(|w| &mut w.info).chain(std::iter::once(&mut self.workspace_info)) {
            if info.root.as_deref() == Some(cwd) { info.root = Some(root.to_owned()); }
        }
        self.dirty = true;
        if self.workspaces.is_empty() || !self.tabs.iter().any(|t| t.root.contains(pane)) { return; }
        let same = |dir: &str| workspace_root_depth(dir, root).is_some() && workspace_root_depth(root, dir).is_some();
        if !same(cwd) || self.workspaces.iter().map(|w| &w.info).chain(std::iter::once(&self.workspace_info)).filter_map(|i| i.root.as_deref()).any(same) { return; }
        let Some(name) = std::path::Path::new(root).file_name().and_then(|f| f.to_str()) else { return };
        let key = if cfg!(windows) { root.replace('/', "\\").to_lowercase() } else { root.to_owned() };
        if OFFERED.lock().unwrap_or_else(|e| e.into_inner()).contains(&key) || self.workspace_offers.iter().any(|offer| offer.key == key) { return; }
        self.workspace_offers.push_back(WorkspaceOffer { pane, key, root: root.into(), name: name.into(), button: Default::default(), until: None });
    }

    pub(crate) fn retain_workspace_offers(&mut self) {
        self.workspace_offers.retain(|offer| self.tabs.iter().any(|tab| tab.root.contains(offer.pane)));
    }

    pub(crate) fn expire_workspace_offers(&mut self, now: std::time::Instant) {
        self.retain_workspace_offers();
        if self.workspace_offers.is_empty() { return; }
        let mut offered = OFFERED.lock().unwrap_or_else(|e| e.into_inner());
        while self.workspace_offers.front().is_some_and(|offer| offered.contains(&offer.key) || offer.until.is_some_and(|until| now >= until)) {
            offered.insert(self.workspace_offers.pop_front().unwrap().key);
            self.dirty = true;
        }
    }

    pub(crate) fn accept_workspace_offer(&mut self, x: f32, y: f32) -> bool {
        self.retain_workspace_offers();
        if !self.workspace_offers.front().is_some_and(|offer| offer.button.contains(x, y)) { return false; }
        let WorkspaceOffer { pane, root, name, key, .. } = self.workspace_offers.pop_front().unwrap();
        OFFERED.lock().unwrap_or_else(|e| e.into_inner()).insert(key);
        let Some(index) = self.tabs.iter().position(|t| t.root.contains(pane)) else { return true };
        let base: String = name.chars().filter(|c| !c.is_control()).take(MAX_NAME_CHARS - 12).collect();
        if base.trim().is_empty() { return true; }
        let mut name = base.clone();
        let mut suffix = 2;
        while std::iter::once(&self.workspace).chain(self.workspaces.iter().map(|w| &w.name)).any(|w| workspace_label(w.as_deref()).to_lowercase() == name.trim().to_lowercase()) {
            name = format!("{base} ({suffix})");
            suffix += 1;
        }
        let tab = self.tabs.remove(index);
        self.mru.remove(tab.key);
        if index < self.active || self.active >= self.tabs.len() { self.active = self.active.saturating_sub(1); }
        self.submit_workspace_name(false, &name);
        self.workspace_info.root = Some(root);
        self.mru.visit(tab.key);
        self.tabs.push(tab);
        self.active = 0;
        self.dirty = true;
        true
    }

    pub(crate) fn request_workspace_delete(&mut self, value: &str) {
        let Some(workspace) = value.parse::<usize>().ok().and_then(|i| self.workspaces.get(i)) else {
            self.toast(t("Switch to another workspace before deleting this one").into(), TOAST);
            return;
        };
        let name = workspace.name.clone();
        self.close_confirm = Some(crate::close::CloseConfirm {
            target: crate::close::CloseTarget::Workspace(name.clone()), programs: vec![workspace_label(name.as_deref()).into()],
            ssh: false, button: 1, heading: Vec::new(), opened_at: self.clock(),
        });
        self.overlay = None;
        self.dirty = true;
    }

    pub(crate) fn delete_workspace(&mut self, name: Option<&str>) {
        if name == self.workspace.as_deref() { return; }
        let Some(index) = self.workspaces.iter().position(|w| w.name.as_deref() == name) else { return };
        let removed = self.workspaces.remove(index);
        self.discard_pending_workspace(&removed.name);
        for pane in removed.tabs.iter().flat_map(|tab| tab.root.panes()) { self.release_pane(pane); }
        self.dirty = true;
    }

    pub(crate) fn restore_workspace_colors(&mut self) {
        if self.workspaces.is_empty() { return; }
        let mut used: Vec<_> = self.workspaces.iter().filter_map(|w| w.info.color).chain(self.workspace_info.color).collect();
        for info in self.workspaces.iter_mut().map(|w| &mut w.info).chain(std::iter::once(&mut self.workspace_info)) {
            if info.color.is_none() {
                let color = workspace_color(&used);
                info.color = Some(color);
                used.push(color);
            }
        }
    }

    pub(crate) fn write_window_title(&self, out: &mut String) {
        if self.workspace.is_some() || !self.workspaces.is_empty() {
            out.push_str(workspace_label(self.workspace.as_deref()));
        }
        if let Some(tab) = self.tabs.get(self.active) {
            let prefix = out.len();
            if prefix != 0 { out.push_str(" · "); }
            let start = out.len();
            self.write_tab_title(tab, out);
            if out.len() == start { out.truncate(prefix); }
        }
    }

    pub(crate) fn all_tabs(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter().chain(self.workspaces.iter().flat_map(|workspace| &workspace.tabs))
    }

    pub(crate) fn all_tabs_mut(&mut self) -> impl Iterator<Item = &mut Tab> {
        self.tabs.iter_mut().chain(self.workspaces.iter_mut().flat_map(|workspace| &mut workspace.tabs))
    }

    pub(crate) fn close_window_if_no_tabs(&mut self) -> bool {
        if !self.delegated_window && self.pending_closes.is_empty() && self.config.terminal.close_window_with_last_tab && self.all_tabs().next().is_none() {
            if self.saving_settings() {
                self.close_empty_after_save = true;
                return false;
            }
            if !self.confirm_settings_saved() { return false; }
            self.push(Effect::Close);
            true
        } else {
            false
        }
    }

    pub(crate) fn close_hidden_pane(&mut self, pane: PaneId) {
        let location = self.workspaces.iter().enumerate().find_map(|(workspace, state)| {
            state.tabs.iter().position(|tab| tab.root.contains(pane)).map(|tab| (workspace, tab))
        });
        let Some((workspace, index)) = location else { return };
        self.release_pane(pane);
        let state = &mut self.workspaces[workspace];
        if state.tabs[index].root == crate::panes::Node::Leaf(pane) {
            let tab = state.tabs.remove(index);
            state.mru.remove(tab.key);
            if state.active > index || state.active >= state.tabs.len() {
                state.active = state.active.saturating_sub(1);
            }
            self.close_window_if_no_tabs();
        } else {
            state.tabs[index].remove_leaf(pane);
        }
        self.dirty = true;
    }

    pub(crate) fn workspace_picks(&self) -> Vec<Pick> {
        let mut rows = vec![(true, self.workspace.as_deref(), &self.workspace_info, &self.tabs, String::new())];
        rows.extend(self.workspaces.iter().enumerate().map(|(index, w)| (false, w.name.as_deref(), &w.info, &w.tabs, index.to_string())));
        let cwd = self.focused_pane().and_then(|id| self.terminal(id)?.lock().cwd().map(str::to_owned))
            .or_else(|| self.focused_pane().and_then(|id| self.panes.get(&id)?.pending.as_ref()?.cwd.clone()));
        rows.sort_by_cached_key(|(_, _, info, _, _)| {
            let depth = cwd.as_deref().zip(info.root.as_deref()).and_then(|(cwd, root)| workspace_root_depth(cwd, root));
            std::cmp::Reverse((depth, info.last_used))
        });
        rows.into_iter().map(|(current, name, info, tabs, value)| {
            let count = tf("Tabs: {count}", &[("count", &tabs.len().to_string())]);
            let unseen = tabs.iter().enumerate().any(|(i, tab)| (!current || i != self.active) && tab.root.panes().iter()
                .filter_map(|id| self.panes.get(id)).any(|p| p.terminal.lock().output_seq() != p.seen));
            Pick { label: workspace_label(name).into(), value, tint: info.color, note: info.note.lines().next().unwrap_or_default().into(),
                badge: if unseen { "●".into() } else { String::new() },
                hint: if current { format!("{} · {count}", t("Current workspace")) } else { count }, ..Default::default() }
        }).collect()
    }

    pub(crate) fn open_workspace_name(&mut self, rename: bool) {
        self.open_overlay(OverlayKind::WorkspaceName { rename });
    }

    pub(crate) fn submit_workspace_name(&mut self, rename: bool, value: &str) {
        let name = value.trim();
        if name.is_empty() || name.chars().any(char::is_control) || name.chars().count() > MAX_NAME_CHARS {
            return;
        }
        let folded = name.to_lowercase();
        let in_use = |other: Option<&str>| folded == workspace_label(other).to_lowercase();
        if self.workspaces.iter().any(|workspace| in_use(workspace.name.as_deref())) || (!rename && in_use(self.workspace.as_deref())) {
            self.toast(t("Workspace name is already in use").into(), TOAST);
            return;
        }
        self.overlay = None;
        if rename {
            self.rename_workspace(self.workspace.clone(), name);
        } else {
            if self.workspace_info.last_used == 0 { self.workspace_info.last_used = visited_now(); }
            let previous = self.replace_workspace(Workspace { name: Some(name.into()), info: WorkspaceInfo { last_used: visited_now(), ..Default::default() }, ..Workspace::default() });
            self.workspaces.insert(0, previous);
            self.restore_workspace_colors();
        }
    }

    pub(crate) fn choose_workspace(&mut self, value: &str) {
        if let Ok(index) = value.parse::<usize>() {
            self.switch_workspace(index);
        }
    }

    pub(crate) fn switch_workspace(&mut self, index: usize) {
        if index < self.workspaces.len() {
            let mut target = self.workspaces.remove(index);
            target.info.last_used = visited_now();
            let previous = self.replace_workspace(target);
            self.workspaces.insert(0, previous);
        }
    }

    pub(crate) fn activate_workspace_for_pane(&mut self, pane: PaneId) -> bool {
        if self.tabs.iter().any(|tab| tab.root.contains(pane)) {
            return true;
        }
        if let Some(index) = self.workspaces.iter().position(|workspace| workspace.tabs.iter().any(|tab| tab.root.contains(pane))) {
            self.switch_workspace(index);
            return true;
        }
        false
    }

    pub(crate) fn hidden_workspace_search_panes(&self, limit: usize) -> Vec<(PaneId, String)> {
        let mut panes = Vec::new();
        if limit == 0 { return panes; }
        for workspace in &self.workspaces {
            let name = workspace_label(workspace.name.as_deref());
            for tab in &workspace.tabs {
                let title = self.title_for_tab(tab);
                if tab.root.any_pane(|pane| {
                    let Some(state) = self.panes.get(&pane) else { return false };
                    let label = state.name.as_deref().unwrap_or(&state.profile.name);
                    let source = if title == label { format!("{name} · {title}") } else { format!("{name} · {title} · {label}") };
                    #[cfg(test)]
                    SEARCH_LABELS.set(SEARCH_LABELS.get() + 1);
                    panes.push((pane, source));
                    panes.len() == limit
                }) { return panes; }
            }
        }
        panes
    }

    pub(crate) fn show_tab_by_key(&mut self, key: u64) {
        if let Some(index) = self.workspaces.iter().position(|workspace| workspace.tabs.iter().any(|tab| tab.key == key)) {
            self.switch_workspace(index);
        }
        if let Some(index) = self.tabs.iter().position(|tab| tab.key == key) {
            self.activate(index);
        }
    }
}

#[cfg(test)]
#[path = "../test/workspaces.rs"]
mod tests;
