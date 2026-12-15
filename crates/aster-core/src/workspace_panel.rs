use crate::app::{App, TOAST};
use crate::i18n::t;
use crate::input::MouseButton;
use crate::keymap::Action;
use crate::overlay::{OverlayKind, Pick};
use crate::panes::PaneId;
use crate::session::WorkspaceInfo;
use crate::workspaces::workspace_label;
use aster_gfx::render::Rect;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Id(pub Option<String>);

pub(crate) enum Target { Workspace, Tab(u64), Pane(u64, PaneId) }

pub(crate) struct Row {
    workspace: Id,
    pub target: Target,
    pub title: String,
    pub active: bool,
    pub activity: bool,
    pub needs_input: bool,
    pub color: Option<u32>,
    pub pinned: bool,
}

impl App {
    pub(crate) fn workspace_info_mut(&mut self, id: &Id) -> Option<&mut WorkspaceInfo> {
        if self.workspace == id.0 { return Some(&mut self.workspace_info); }
        self.workspaces.iter_mut().find(|w| w.name == id.0).map(|w| &mut w.info)
    }

    pub(crate) fn workspace_row_count(&self) -> usize {
        let mut count = 1 + self.workspaces.len();
        for tab in self.all_tabs() {
            count += 1;
            tab.root.any_pane(|_| { count += 1; false });
        }
        count
    }

    pub(crate) fn workspace_rows(&self, visible: std::ops::Range<usize>) -> Vec<Row> {
        let current = (true, &self.workspace, &self.workspace_info, self.tabs.as_slice());
        let mut spaces: Vec<_> = std::iter::once(current).chain(self.workspaces.iter().map(|w| (false, &w.name, &w.info, w.tabs.as_slice()))).collect();
        spaces.sort_by_key(|(_, _, info, _)| std::cmp::Reverse((info.pinned, info.last_used)));
        let mut rows = Vec::new();
        let mut at = 0;
        for (current, name, info, tabs) in spaces {
            if at >= visible.end { break; }
            let workspace = visible.contains(&at).then_some(rows.len());
            if workspace.is_some() {
                rows.push(Row { workspace: Id(name.clone()), target: Target::Workspace, title: workspace_label(name.as_deref()).into(),
                    active: current, activity: false, needs_input: false, color: info.color, pinned: info.pinned });
            }
            at += 1;
            for (index, tab) in tabs.iter().enumerate() {
                if at >= visible.end && workspace.is_none() { break; }
                let active = current && index == self.active;
                let heading = visible.contains(&at).then_some(rows.len());
                if heading.is_some() {
                    rows.push(Row { workspace: Id(name.clone()), target: Target::Tab(tab.key), title: self.title_for_tab(tab),
                        active, activity: false, needs_input: false, color: None, pinned: false });
                }
                at += 1;
                tab.root.any_pane(|id| {
                    let shown = visible.contains(&at);
                    at += 1;
                    if !shown && workspace.is_none() && heading.is_none() { return false; }
                    let focused = active && tab.focus == id;
                    let pane = self.panes.get(&id);
                    let needs_input = pane.is_some_and(|p| p.status.needs_input || p.status.state == Some(aster_vt::ProgramState::Waiting) || p.notes.attention);
                    let activity = !focused && pane.is_some_and(|p| p.terminal.lock().output_seq() != p.seen);
                    if shown {
                        let title = pane.map_or_else(|| self.title_for_tab(tab), |p| p.name.as_ref().unwrap_or(&p.profile.name).clone());
                        rows.push(Row { workspace: Id(name.clone()), target: Target::Pane(tab.key, id), title,
                            active: focused, activity, needs_input, color: None, pinned: false });
                    }
                    for parent in workspace.into_iter().chain(heading) {
                        rows[parent].needs_input |= needs_input;
                        rows[parent].activity |= activity;
                    }
                    false
                });
            }
        }
        rows
    }

    pub(crate) fn place_workspace_panel(&self, chrome: &mut crate::tabs::Chrome) {
        if self.workspace_panel.is_none() { return; }
        let r = chrome.content;
        let w = (crate::profile_sidebar::DEFAULT_WIDTH * self.ui()).round().min((r.w * 0.4).floor());
        if w < self.ui() * 76.0 || r.h < self.ui() * 54.0 { return; }
        chrome.workspaces = Rect::new(r.x, r.y, w, r.h);
        chrome.content = Rect::new(r.x + w, r.y, r.w - w, r.h);
    }

    pub(crate) fn workspace_panel_down(&mut self, x: f32, y: f32, button: MouseButton) -> bool {
        let rect = self.chrome.workspaces;
        if rect.w <= 0.0 || !rect.contains(x, y) { return false; }
        let geo = self.sidebar_geometry_at(rect);
        let scroll = self.workspace_panel.unwrap_or(0).min(self.workspace_row_count().saturating_sub(geo.visible()));
        let Some(row) = geo.hit_row(x, y, scroll as f32).and_then(|i| self.workspace_rows(i..i + 1).pop()) else { return true };
        self.blur_sidebar();
        if button == MouseButton::Right {
            let pinned = self.workspace_info_mut(&row.workspace).is_some_and(|info| info.pinned);
            self.open_workspace_menu(row.workspace, pinned, x, y);
        } else if button == MouseButton::Left {
            match row.target {
                Target::Workspace => if let Some(i) = self.workspaces.iter().position(|w| w.name == row.workspace.0) { self.choose_workspace(&i.to_string()); },
                Target::Tab(key) => self.show_tab_by_key(key),
                Target::Pane(key, id) => { self.show_tab_by_key(key); self.focus_pane(id); }
            }
        }
        self.dirty = true;
        true
    }

    pub(crate) fn workspace_panel_wheel(&mut self, x: f32, y: f32, dy: f32, pixels: Option<f32>) -> bool {
        let rect = self.chrome.workspaces;
        if rect.w <= 0.0 || !rect.contains(x, y) { return false; }
        let geo = self.sidebar_geometry_at(rect);
        let max = self.workspace_row_count().saturating_sub(geo.visible());
        let delta = pixels.map_or(dy * 3.0, |px| px / geo.row_height);
        self.workspace_panel = Some(self.workspace_panel.unwrap_or(0).min(max).saturating_add_signed((-delta).round() as isize).min(max));
        self.dirty = true;
        true
    }

    pub(crate) fn workspace_action(&mut self, id: Id, action: Action) {
        let Some(info) = self.workspace_info_mut(&id) else { return };
        let kind = match action {
            Action::PinWorkspace => { info.pinned = !info.pinned; self.dirty = true; return; }
            Action::EditWorkspaceNote => { let text = info.note.clone(); return self.edit_workspace_note(id, text); }
            Action::WorkspaceColor => OverlayKind::WorkspaceColor,
            Action::WorkspaceProfile => OverlayKind::WorkspaceProfile,
            Action::RenameWorkspace => OverlayKind::WorkspaceName { rename: true },
            Action::DeleteWorkspace => {
                let value = self.workspaces.iter().position(|w| w.name == id.0).map(|i| i.to_string()).unwrap_or_default();
                return self.request_workspace_delete(&value);
            }
            _ => return,
        };
        self.open_overlay(kind);
        if let Some(o) = &mut self.overlay {
            if action == Action::RenameWorkspace { o.set_query(workspace_label(id.0.as_deref())); }
            o.workspace_target = Some(id);
        }
    }

    pub(crate) fn workspace_profile_picks(&self) -> Vec<Pick> {
        std::iter::once(Pick { label: t("Default profile for new tabs").into(), ..Pick::default() })
            .chain(self.profiles.iter().filter(|p| !self.config.profile_hidden(p)).map(|p| Pick { label: p.name.clone(), value: p.id.clone(), ..Pick::default() })).collect()
    }

    pub(crate) fn submit_workspace_edit(&mut self, kind: OverlayKind, value: &str) {
        let Some(id) = self.overlay.as_ref().and_then(|o| o.workspace_target.clone()) else { return };
        if matches!(kind, OverlayKind::WorkspaceName { .. }) {
            let name = value.trim();
            if name.is_empty() || name.chars().count() > crate::workspaces::MAX_NAME_CHARS || name.chars().any(char::is_control) { return; }
            if std::iter::once(&self.workspace).chain(self.workspaces.iter().map(|w| &w.name)).any(|other| other != &id.0 && workspace_label(other.as_deref()).to_lowercase() == name.to_lowercase()) {
                return self.toast(t("Workspace name is already in use").into(), TOAST);
            }
            if id.0 == self.workspace { self.workspace = Some(name.into()); }
            else if let Some(w) = self.workspaces.iter_mut().find(|w| w.name == id.0) { w.name = Some(name.into()); }
        } else if let Some(info) = self.workspace_info_mut(&id) {
            match kind {
                OverlayKind::WorkspaceColor => info.color = value.strip_prefix('#').and_then(|s| u32::from_str_radix(s, 16).ok()),
                OverlayKind::WorkspaceProfile => info.default_profile = (!value.is_empty()).then(|| value.to_owned()),
                _ => return,
            }
        }
        self.overlay = None;
        self.dirty = true;
    }
}
