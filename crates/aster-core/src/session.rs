use crate::app::{App, Pane, Tab};
use crate::panes::{Axis, Node, PaneId};
use crate::profile::Profile;
use serde::{Deserialize, Serialize};

#[path = "session_tree.rs"]
mod tree;

pub const BUFFER_LINES: usize = 1000;

pub fn recovery_warning(file: &str) -> String {
    crate::i18n::tf("Cannot read session.json. Saving to {file} until the next launch.", &[("file", file)])
}

pub fn unsaved_warning(safe_mode: bool) -> &'static str {
    if safe_mode { crate::i18n::t("Safe mode: extensions are off and tabs will not be saved") }
    else { crate::i18n::t("Another Aster is running. Tabs opened here will not be saved.") }
}

pub fn foreign_host_warning() -> &'static str {
    crate::i18n::t("Persistent sessions are held by an Aster with another configuration folder")
}

impl App {
    pub fn warn_session_recovery(&mut self, text: String) {
        self.toast(text, std::time::Duration::from_secs(8));
    }
}

#[cfg(test)]
thread_local! { static CAPTURED_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionState {
    pub windows: Vec<WindowState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_folders: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    #[serde(flatten)]
    pub workspace_info: WorkspaceInfo,
    pub tabs: Vec<TabState>,
    pub active: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<WorkspaceState>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub closed: Vec<TabState>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceState {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub closed: Vec<TabState>,
    #[serde(flatten)]
    pub info: WorkspaceInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub tabs: Vec<TabState>,
    pub active: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceInfo {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(rename = "default-profile", skip_serializing_if = "Option::is_none")]
    pub default_profile: Option<String>,
    pub pinned: bool,
    pub last_used: u64,
    pub root: Option<String>,
    pub color: Option<u32>,
}

impl WindowState {
    pub fn has_layout(&self) -> bool {
        !self.tabs.is_empty() || self.workspace.is_some() || !self.workspaces.is_empty()
    }

    pub fn all_tabs(&self) -> impl Iterator<Item = &TabState> {
        self.tabs.iter().chain(self.workspaces.iter().flat_map(|workspace| &workspace.tabs))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TabState {
    #[serde(default)]
    pub pinned: bool,
    #[serde(with = "tree")]
    pub root: NodeState,
    pub focus: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum NodeState {
    Viewer { file: crate::file_viewer::SavedFile },
    Pane(Box<PaneState>),
    Split { vertical: bool, ratio: f32, #[serde(default, skip_serializing_if = "Option::is_none")] expanded: Option<usize>, a: Box<NodeState>, b: Box<NodeState> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ProfileLayout {
    Pane { profile: String, cwd: Option<String>, #[serde(flatten)] options: Box<crate::layout_start::Options> },
    Split { vertical: bool, ratio: f32, #[serde(flatten)] options: Box<crate::layout_start::Options>, #[serde(default, skip_serializing_if = "Option::is_none")] expanded: Option<usize>, a: Box<ProfileLayout>, b: Box<ProfileLayout> },
}

impl ProfileLayout {
    fn resolve(&self, profiles: &[Profile], private: bool) -> Result<NodeState, String> {
        Ok(match self {
            Self::Pane { profile, cwd, options } => {
                let source = profiles.iter().find(|p| &p.id == profile && p.layout.is_none()).ok_or_else(|| profile.clone())?;
                let mut source = source.clone();
                source.private |= private;
                if cwd.is_some() {
                    source.cwd.clone_from(cwd);
                }
                if options.color.is_some() { source.color.clone_from(&options.color); }
                NodeState::Pane(Box::new(PaneState { lookup: None, profile: source, cwd: cwd.clone(), buffer: Vec::new(), name: options.title.clone(), host_id: None, elevated: false }))
            }
            Self::Split { vertical, ratio, expanded, a, b, .. } => NodeState::Split { expanded: *expanded,
                vertical: *vertical, ratio: if ratio.is_finite() { *ratio } else { 0.5 },
                a: Box::new(a.resolve(profiles, private)?), b: Box::new(b.resolve(profiles, private)?),
            },
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaneState {
    #[serde(skip)]
    pub(crate) lookup: Option<crate::folders::Lookup>,
    pub profile: Profile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub buffer: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub elevated: bool,
}

impl NodeState {
    fn discard_output(&mut self) {
        match self {
            Self::Viewer { .. } => {}
            Self::Pane(pane) => pane.buffer = Vec::new(),
            Self::Split { a, b, .. } => { a.discard_output(); b.discard_output(); }
        }
    }
}

impl App {
    pub(crate) fn discard_closed_output(&mut self) {
        for tab in self.closed_tabs.iter_mut().chain(self.workspaces.iter_mut().flat_map(|w| &mut w.closed_tabs)) {
            tab.root.discard_output();
        }
    }
}

impl SessionState {
    pub fn parse(text: &str) -> Option<SessionState> {
        serde_json::from_str(text).ok()
    }

    pub fn to_text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

fn restore_text(lines: &[String]) -> Vec<u8> {
    let mut output = Vec::new();
    for line in lines {
        output.extend_from_slice(line.as_bytes());
        output.extend_from_slice(b"\r\n");
    }
    output
}

pub(crate) fn restore_history_text(lines: &[String]) -> Vec<u8> {
    let mut output = restore_text(lines);
    output.extend_from_slice(b"\x1b[2J\x1b[H");
    output
}

#[derive(Clone, Copy)]
enum RestoreMode {
    ClosedTab,
    Startup { hosted: bool },
}

impl Pane {
    pub(crate) fn restore_history(&mut self) {
        if let Some(lines) = self.restore_buffer.take() { self.restore_output(&restore_history_text(&lines)); }
        if std::mem::take(&mut self.lost_elevation) {
            self.restore_output(format!("\x1b[0;2m{}\x1b[0m\r\n", crate::i18n::t("[Restored without administrator rights]")).as_bytes());
        }
    }

    fn restore_output(&mut self, output: &[u8]) {
        let mut terminal = self.terminal.lock();
        terminal.feed_saved_output(output);
        self.seen = terminal.output_seq();
        self.activity_seq = self.seen;
    }
}

impl App {
    pub(crate) fn profile_tree(&mut self, profile: Profile, cwd: Option<String>, side: Option<crate::panes::Side>) -> Option<(Node, PaneId)> {
        let Some(layout) = profile.layout.as_ref() else { let id = self.new_pane_in(profile, cwd); return Some((Node::Leaf(id), id)) };
        if layout.deferred() {
            let lookup = if cwd.is_none() && profile.cwd.is_none() { self.focused_pane().and_then(|id| self.folder_lookup(id)) } else { None };
            let folder = cwd.or_else(|| profile.cwd.clone()).or_else(|| self.focused_pane().and_then(|id| self.pane_cwd(id)));
            let request = crate::layout_start::Request { profile, folder, split: side.zip(self.focused_pane()) };
            self.queue_folder_action(crate::folder_saves::Action::Template(Box::new(request), lookup));
            return None;
        }
        match layout.resolve(&self.profiles, profile.private) {
            Ok(state) => {
                let root = self.build(&state);
                let mut focus = None;
                layout.configure(&root, self, &mut focus);
                let focus = focus.unwrap_or_else(|| root.panes()[0]);
                Some((root, focus))
            }
            Err(id) => {
                self.toast(crate::i18n::tf("Layout profile unavailable: {id}", &[("id", &id)]), crate::app::TOAST);
                self.dirty = true;
                None
            }
        }
    }

    pub(crate) fn capture_layout(&self, node: &Node, focus: PaneId, layout_id: &str, config: &mut crate::config::Config) -> Option<ProfileLayout> {
        Some(match node {
            Node::Leaf(id) => {
                let pane = self.panes.get(id).filter(|p| !p.profile.private)?;
                let source = &pane.source_profile;
                let profile = if self.profiles.iter().any(|p| p.id == source.id && p.layout.is_none()) {
                    source.id.clone()
                } else {
                    let base = format!("{layout_id}/pane-{id}");
                    let id = std::iter::once(base.clone()).chain((2..).map(|n| format!("{base}-{n}")))
                        .find(|id| self.profiles.iter().chain(&config.profiles).all(|p| &p.id != id))?;
                    config.profiles.push(Profile { id: id.clone(), hidden: true, builtin: false, elevated: false, hold: false, ..source.clone() });
                    id
                };
                ProfileLayout::Pane { options: Box::new(crate::layout_start::Options { lookup: self.folder_lookup(*id), title: pane.name.clone(), focus: *id == focus, ..Default::default() }), profile, cwd: self.pane_cwd(*id).or_else(|| pane.profile.cwd.clone()) }
            }
            Node::Split { axis, ratio, expanded, a, b } => ProfileLayout::Split { options: Default::default(),
                expanded: expanded.and_then(|id| node.panes().iter().position(|&p| p == id)),
                vertical: *axis == Axis::Vertical, ratio: *ratio,
                a: Box::new(self.capture_layout(a, focus, layout_id, config)?), b: Box::new(self.capture_layout(b, focus, layout_id, config)?),
            },
        })
    }

    pub(crate) fn can_save_layout(&self) -> bool {
        self.tabs.get(self.active).is_some_and(|tab| matches!(tab.root, Node::Split { .. }))
    }

    pub(crate) fn save_as_profile(&mut self, layout: bool) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        let Some(tab) = self.tabs.get(self.active) else { return };
        let Some(pane) = self.panes.get(&tab.focus).filter(|p| !p.profile.private || layout) else { return };
        let name = crate::i18n::tf("{title} (saved)", &[("title", &self.public_tab_title(tab))]);
        let id = self.custom_profile_id(&name);
        let mut config = self.config.clone();
        let profile = if layout {
            if !self.can_save_layout() { return; }
            let Some(root) = self.public_layout(&tab.root) else { return };
            let Some(tree) = self.capture_layout(&root, tab.focus, &id, &mut config) else { return };
            Profile { layout: Some(tree), ..Profile::default() }
        } else {
            Profile { cwd: self.pane_cwd(tab.focus).or_else(|| pane.profile.cwd.clone()), ..pane.profile.clone() }
        };
        let lookup = if layout { None } else { self.folder_lookup(tab.focus) };
        let profile = Profile { id, name, hidden: false, builtin: false, elevated: false, hold: false, ..profile };
        let hidden = config.profiles.split_off(self.config.profiles.len());
        self.queue_folder_action(crate::folder_saves::Action::Profile(Box::new(profile), hidden, lookup));
    }

    pub fn pane_host_id(&self, pane: PaneId) -> Option<u64> {
        self.panes.get(&pane)?.host_id
    }

    pub fn set_pane_host_id(&mut self, pane: PaneId, id: Option<u64>) {
        if let Some(pane) = self.panes.get_mut(&pane) { pane.host_id = id; }
    }

    pub fn pane_allows_output_stream(&self, pane: PaneId) -> bool {
        self.panes.get(&pane).is_some_and(|p| !p.profile.private && !p.profile.viewer)
    }

    pub fn pane_profile_id(&self, pane: PaneId) -> Option<&str> { self.panes.get(&pane).map(|p| p.profile.id.as_str()) }

    pub fn pane_profile_name(&self, pane: PaneId) -> Option<&str> {
        self.panes.get(&pane).map(|pane| pane.profile.name.as_str())
    }

    pub fn finish_pane_restore(&mut self, id: PaneId, reattached: bool) {
        let Some(pane) = self.panes.get_mut(&id) else { return };
        if reattached {
            pane.restore_buffer = None;
            pane.lost_elevation = false;
        } else {
            pane.restore_history();
        }
    }

    fn node_state(&self, node: &Node, checkpoint: bool) -> Option<NodeState> {
        Some(match node {
            Node::Leaf(id) => {
                if let Some(file) = self.saved_files.get(id) { return Some(NodeState::Viewer { file: file.clone() }); }
                let pane = self.panes.get(id).filter(|p| !p.profile.hold && !p.profile.private)?;
                let (cwd, buffer) = if checkpoint {
                    let cwd = pane.known_folder().or_else(|| pane.profile.cwd.clone());
                    (cwd, Vec::new())
                } else {
                    let cwd = self.pane_cwd(*id);
                    let buffer = if let Some(mask) = &self.secret_patterns {
                        pane.restore_buffer.as_deref().map_or_else(
                            || mask.saved_tail(&pane.terminal, BUFFER_LINES),
                            |lines| mask.mask_saved_lines(lines.to_vec()),
                        )
                    } else {
                        pane.restore_buffer.as_deref().map_or_else(|| {
                            let snapshot = pane.terminal.lock().saved_tail_snapshot(BUFFER_LINES);
                            snapshot.serialize(|text| std::borrow::Cow::Borrowed(text))
                        }, <[String]>::to_vec)
                    };
                    #[cfg(test)]
                    CAPTURED_BYTES.set(CAPTURED_BYTES.get() + buffer.iter().map(String::len).sum::<usize>());
                    (cwd, buffer)
                };
                let lookup = if checkpoint { None } else { self.folder_lookup(*id) };
                let elevated = pane.source_profile.elevated || pane.lost_elevation && !crate::profile::effective(&pane.source_profile, &self.config).elevated;
                NodeState::Pane(Box::new(PaneState { lookup, profile: pane.source_profile.clone(), name: pane.name.clone(), cwd, buffer, host_id: pane.host_id, elevated }))
            }
            Node::Split { axis, ratio, expanded, a, b } => match (self.node_state(a, checkpoint), self.node_state(b, checkpoint)) {
                (Some(a), Some(b)) => NodeState::Split {
                    expanded: expanded.map(|id| node.panes().into_iter().filter(|p| self.saved_files.contains_key(p) || self.panes.get(p).is_some_and(|p| !p.profile.hold && !p.profile.private)).position(|p| p == id).unwrap_or(0)),
                    vertical: *axis == Axis::Vertical, ratio: *ratio, a: Box::new(a), b: Box::new(b) },
                (Some(one), None) | (None, Some(one)) => one,
                (None, None) => return None,
            },
        })
    }

    pub(crate) fn tab_state(&self, index: usize) -> Option<TabState> {
        self.capture_tab(self.tabs.get(index)?, false)
    }

    pub(crate) fn capture_tab(&self, t: &Tab, checkpoint: bool) -> Option<TabState> {
        let root = self.node_state(&t.root, checkpoint)?;
        let focus = t.root.panes().into_iter().filter(|id| self.saved_files.contains_key(id) || self.panes.get(id).is_some_and(|pane| !pane.profile.hold && !pane.profile.private))
            .position(|id| id == t.focus).unwrap_or(0);
        Some(TabState { root, focus, title: t.title.clone(), color: t.color.clone(), pinned: t.pinned })
    }

    pub fn take_closing_snapshot(&mut self) -> Option<WindowState> {
        self.closing.take()
    }

    pub fn return_closing_snapshot(&mut self, state: WindowState) {
        self.closing.get_or_insert(state);
    }

    pub fn session_snapshot(&self) -> WindowState {
        self.closing.clone().unwrap_or_else(|| self.snapshot())
    }

    pub fn snapshot(&self) -> WindowState {
        self.capture_session(false)
    }

    pub fn session_checkpoint(&self) -> WindowState {
        self.capture_session(true)
    }

    fn capture_session(&self, checkpoint: bool) -> WindowState {
        let workspace = self.capture_workspace(&self.workspace_info, self.workspace.as_deref(), &self.tabs, self.active, checkpoint);
        let pending = (!checkpoint && self.config.terminal.remember_closed_tabs).then(|| self.pending_by_workspace());
        let workspaces = self.workspaces.iter().map(|workspace| {
            let mut state = self.capture_workspace(&workspace.info, workspace.name.as_deref(), &workspace.tabs, workspace.active, checkpoint);
            if let Some(grouped) = &pending {
                state.closed = self.saved_closed_tabs(grouped.get(&workspace.name.as_deref()), &workspace.closed_tabs);
            }
            state
        }).collect();
        let closed = if let Some(grouped) = &pending { self.saved_closed_tabs(grouped.get(&self.workspace.as_deref()), &self.closed_tabs) } else { Vec::new() };
        WindowState { workspace_info: workspace.info, tabs: workspace.tabs, active: workspace.active, workspace: workspace.name, workspaces, closed }
    }

    fn capture_workspace(&self, info: &WorkspaceInfo, name: Option<&str>, tabs: &[Tab], active: usize, checkpoint: bool) -> WorkspaceState {
        let mut state = WorkspaceState { info: info.clone(), name: name.map(str::to_owned), ..WorkspaceState::default() };
        for (index, tab) in tabs.iter().enumerate() {
            if let Some(tab) = self.capture_tab(tab, checkpoint) {
                if index <= active {
                    state.active = state.tabs.len();
                }
                state.tabs.push(tab);
            }
        }
        state
    }

    pub(crate) fn build(&mut self, state: &NodeState) -> Node {
        self.build_session_node(state, RestoreMode::ClosedTab)
    }

    fn build_session_node(&mut self, state: &NodeState, mode: RestoreMode) -> Node {
        match state {
            NodeState::Viewer { file } => Node::Leaf(self.restore_file_view(file)),
            NodeState::Pane(p) => {
                let profile = Profile { elevated: false, ..p.profile.clone() };
                let id: PaneId = self.new_pane_in(profile, p.cwd.clone());
                if let Some(pane) = self.panes.get_mut(&id) {
                    pane.folder.inherited.clone_from(&p.lookup);
                    pane.host_id = p.host_id.filter(|_| matches!(mode, RestoreMode::Startup { hosted: true }) && pane.profile.is_local());
                    let dropped = matches!(mode, RestoreMode::Startup { .. }) && pane.drop_elevation();
                    pane.lost_elevation = dropped || p.elevated && !pane.profile.elevated;
                    pane.name = p.name.clone().filter(|name| !name.trim().is_empty());
                    if !p.buffer.is_empty() {
                        pane.restore_buffer = Some(p.buffer.clone().into());
                    }
                }
                Node::Leaf(id)
            }
            NodeState::Split { vertical, ratio, expanded, a, b } => {
                let a = self.build_session_node(a, mode);
                let b = self.build_session_node(b, mode);
                let expanded = expanded.and_then(|i| a.panes().into_iter().chain(b.panes()).nth(i));
                Node::Split { expanded, axis: if *vertical { Axis::Vertical } else { Axis::Horizontal }, ratio: ratio.clamp(0.05, 0.95), a: Box::new(a), b: Box::new(b) }
            }
        }
    }

    pub fn restore(&mut self, state: &WindowState) -> bool {
        let existing = std::mem::take(&mut self.tabs);
        let (tabs, active) = self.restore_tabs(existing, &state.tabs, state.active);
        self.tabs = tabs;
        self.active = active;
        self.workspace.clone_from(&state.workspace);
        self.workspace_info.clone_from(&state.workspace_info);
        if self.config.terminal.remember_closed_tabs && self.closed_tabs.is_empty() {
            self.closed_tabs = state.closed.iter().rev().take(crate::app::CLOSED_TABS).rev().cloned().collect();
        }
        for workspace in &state.workspaces {
            let (tabs, active) = self.restore_tabs(Vec::new(), &workspace.tabs, workspace.active);
            let closed_tabs = if self.config.terminal.remember_closed_tabs {
                workspace.closed.iter().rev().take(crate::app::CLOSED_TABS).rev().cloned().collect()
            } else { Vec::new() };
            self.workspaces.push(crate::workspaces::Workspace { info: workspace.info.clone(), name: workspace.name.clone(), tabs, active, closed_tabs, ..Default::default() });
        }
        self.dirty = true;
        self.restore_workspace_colors();
        !self.tabs.is_empty() || state.has_layout()
    }

    fn restore_tabs(&mut self, mut tabs: Vec<Tab>, saved: &[TabState], active: usize) -> (Vec<Tab>, usize) {
        tabs.reserve(saved.len());
        for tab in saved {
            let root = self.build_session_node(&tab.root, RestoreMode::Startup { hosted: self.config.terminal.persistent_sessions });
            let order = root.panes();
            self.background_launches.extend(order.iter().copied().filter(|id| self.panes[id].host_id.is_some()));
            let focus = order.get(tab.focus).or(order.first()).copied().unwrap_or(0);
            tabs.push(Tab { title: tab.title.clone(), color: tab.color.clone(), pinned: tab.pinned, ..Tab::new(root, focus) });
        }
        let active = tabs.get(active.min(tabs.len().saturating_sub(1))).map(|tab| tab.key);
        tabs.sort_by_key(|t| !t.pinned);
        let active = tabs.iter().position(|t| Some(t.key) == active).unwrap_or(0);
        (tabs, active)
    }
}

#[cfg(test)]
#[path = "../test/session.rs"]
mod tests;
