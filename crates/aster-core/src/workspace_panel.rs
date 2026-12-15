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

#[cfg(test)]
thread_local! { pub(crate) static PANEL_LOCKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[derive(Clone, Copy)]
pub(crate) enum Target { Workspace, Tab(u64), Pane(u64, PaneId) }

pub(crate) struct Row {
    pub target: Target,
    pub title: String,
    pub active: bool,
    pub activity: bool,
    pub needs_input: bool,
    pub color: Option<u32>,
    pub pinned: bool,
}

#[derive(Default)]
pub(crate) struct Index {
    order: Vec<Space>,
    rows: Vec<Slot>,
    pub(crate) dirty: bool,
    active: Option<(u64, PaneId)>,
}

struct Space {
    index: usize,
    rank: (bool, u64),
    tabs: Vec<(u64, Vec<PaneId>)>,
}

struct Slot {
    space: usize,
    tab: usize,
    target: Target,
    activity: bool,
    needs_input: bool,
}

impl Slot {
    fn new(space: usize, tab: usize, target: Target) -> Self {
        Self { space, tab, target, activity: false, needs_input: false }
    }
}

#[cfg(test)]
thread_local! { pub(crate) static REFRESHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
thread_local! { pub(crate) static PREPARES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

impl Index {
    fn prepare(&mut self, app: &App) {
        #[cfg(test)]
        PREPARES.set(PREPARES.get() + 1);
        let count = app.workspaces.len() + 1;
        if self.order.len() == count && self.order.iter().all(|space| {
            let (_, info, tabs) = app.panel_space(space.index);
            space.rank == (info.pinned, info.last_used) && tabs.len() == space.tabs.len()
                && tabs.iter().zip(&space.tabs).all(|(tab, (key, root))| {
                    let mut leaves = root.iter();
                    tab.key == *key && !tab.root.any_pane(|id| leaves.next() != Some(&id)) && leaves.next().is_none()
                })
        }) { return; }
        self.order.clear();
        self.rows.clear();
        for index in 0..count {
            let (_, info, tabs) = app.panel_space(index);
            self.order.push(Space { index, rank: (info.pinned, info.last_used), tabs: tabs.iter().map(|tab| (tab.key, tab.root.panes())).collect() });
        }
        self.order.sort_by_key(|space| std::cmp::Reverse(space.rank));
        for space in &self.order {
            self.rows.push(Slot::new(space.index, 0, Target::Workspace));
            for (i, (key, root)) in space.tabs.iter().enumerate() {
                self.rows.push(Slot::new(space.index, i, Target::Tab(*key)));
                for &id in root { self.rows.push(Slot::new(space.index, i, Target::Pane(*key, id))); }
            }
        }
        self.dirty = true;
    }

    fn refresh(&mut self, app: &App) {
        let active = app.tabs.get(app.active).map(|t| (t.key, t.focus));
        if !self.dirty && self.active == active { return; }
        #[cfg(test)]
        REFRESHES.set(REFRESHES.get() + 1);
        self.active = active;
        self.dirty = false;
        let mut space = 0;
        let mut tab = 0;
        for i in 0..self.rows.len() {
            self.rows[i].activity = false;
            self.rows[i].needs_input = false;
            match self.rows[i].target {
                Target::Workspace => space = i,
                Target::Tab(_) => tab = i,
                Target::Pane(key, id) => {
                    let Some(pane) = app.panes.get(&id) else { continue };
                    let needs_input = pane.status.needs_input || pane.status.state == Some(aster_vt::ProgramState::Waiting) || pane.notes.attention;
                    let seq = pane.status.panel_seq.get().unwrap_or_else(|| {
                        #[cfg(test)]
                        PANEL_LOCKS.set(PANEL_LOCKS.get() + 1);
                        let seq = pane.terminal.lock().output_seq();
                        pane.status.panel_seq.set(Some(seq));
                        seq
                    });
                    let activity = active != Some((key, id)) && pane.seen != seq;
                    for pos in [space, tab, i] {
                        self.rows[pos].activity |= activity;
                        self.rows[pos].needs_input |= needs_input;
                    }
                }
            }
        }
    }
}

impl App {
    pub(crate) fn workspace_info_mut(&mut self, id: &Id) -> Option<&mut WorkspaceInfo> {
        if self.workspace == id.0 { return Some(&mut self.workspace_info); }
        self.workspaces.iter_mut().find(|w| w.name == id.0).map(|w| &mut w.info)
    }

    fn panel_space(&self, index: usize) -> (&Option<String>, &WorkspaceInfo, &[crate::app::Tab]) {
        if index == 0 { return (&self.workspace, &self.workspace_info, &self.tabs); }
        let space = &self.workspaces[index - 1];
        (&space.name, &space.info, &space.tabs)
    }

    fn panel_index(&self) -> std::cell::RefMut<'_, Index> {
        let mut index = self.workspace_index.borrow_mut();
        index.prepare(self);
        index
    }

    pub(crate) fn workspace_row_count(&self) -> usize { self.panel_index().rows.len() }

    #[cfg(test)]
    pub(crate) fn workspace_rows(&self, visible: std::ops::Range<usize>) -> Vec<Row> {
        self.panel_rows(&mut self.panel_index(), visible)
    }

    pub(crate) fn workspace_window(&self, count: usize) -> (usize, Vec<Row>) {
        let mut index = self.panel_index();
        let scroll = self.workspace_panel.unwrap_or(0).min(index.rows.len().saturating_sub(count));
        (scroll, self.panel_rows(&mut index, scroll..scroll + count))
    }

    fn panel_rows(&self, index: &mut Index, visible: std::ops::Range<usize>) -> Vec<Row> {
        index.refresh(self);
        let end = visible.end.min(index.rows.len());
        index.rows[visible.start.min(end)..end].iter().map(|slot| {
            let (name, info, tabs) = self.panel_space(slot.space);
            let current = slot.space == 0;
            let (title, active) = match slot.target {
                Target::Workspace => (workspace_label(name.as_deref()).into(), current),
                Target::Tab(_) => (self.title_for_tab(&tabs[slot.tab]), current && slot.tab == self.active),
                Target::Pane(_, id) => {
                    let tab = &tabs[slot.tab];
                    let title = self.panes.get(&id).map_or_else(|| self.title_for_tab(tab), |p| p.name.as_ref().unwrap_or(&p.profile.name).clone());
                    (title, current && slot.tab == self.active && tab.focus == id)
                }
            };
            let heading = matches!(slot.target, Target::Workspace);
            Row { target: slot.target, title, active, activity: slot.activity, needs_input: slot.needs_input,
                color: info.color.filter(|_| heading), pinned: heading && info.pinned }
        }).collect()
    }

    fn workspace_hit(&self, index: &Index, i: usize) -> Option<(Id, Target)> {
        let slot = index.rows.get(i)?;
        Some((Id(self.panel_space(slot.space).0.clone()), slot.target))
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
        let index = self.panel_index();
        let scroll = self.workspace_panel.unwrap_or(0).min(index.rows.len().saturating_sub(geo.visible()));
        let Some((workspace, target)) = geo.hit_row(x, y, scroll as f32).and_then(|i| self.workspace_hit(&index, i)) else { return true };
        drop(index);
        self.blur_sidebar();
        if button == MouseButton::Right {
            let pinned = self.workspace_info_mut(&workspace).is_some_and(|info| info.pinned);
            self.open_workspace_menu(workspace, pinned, x, y);
        } else if button == MouseButton::Left {
            match target {
                Target::Workspace => if let Some(i) = self.workspaces.iter().position(|w| w.name == workspace.0) { self.choose_workspace(&i.to_string()); },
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
        self.dirty |= self.list_motion.workspaces.wheel(self.workspace_panel.get_or_insert(0), max, delta, pixels.is_some());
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
            self.rename_workspace(id.0, name);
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
