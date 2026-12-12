use crate::app::{App, Tab, CLOSED_TABS, Drag};
use crate::panes::{Axis, Node, PaneId};
use crate::session::TabState;
use aster_gfx::render::Rect;
use std::time::{Duration, Instant};

pub(crate) struct Pending {
    pub until: Instant,
    workspace: Option<String>,
    index: usize,
    place: Place,
}

enum Place {
    Tab(Tab),
    Split { key: u64, pane: PaneId, slot: Slot },
    Floating(PaneId),
}

struct Slot {
    siblings: Vec<PaneId>,
    first: bool,
    axis: Axis,
    ratio: f32,
    expanded: Option<PaneId>,
}

impl Slot {
    fn find(node: &Node, pane: PaneId) -> Option<Self> {
        let Node::Split { a, b, axis, ratio, expanded } = node else { return None };
        let first = **a == Node::Leaf(pane);
        if first || **b == Node::Leaf(pane) {
            let siblings = if first { b } else { a }.panes();
            return Some(Self { siblings, first, axis: *axis, ratio: *ratio, expanded: *expanded });
        }
        Self::find(a, pane).or_else(|| Self::find(b, pane))
    }

    fn restore(&self, node: &mut Node, pane: PaneId) {
        if let Node::Split { a, b, .. } = node {
            let left = self.siblings.iter().any(|&id| a.contains(id));
            let right = self.siblings.iter().any(|&id| b.contains(id));
            if left && !right { return self.restore(a, pane); }
            if right && !left { return self.restore(b, pane); }
        }
        let other = Box::new(std::mem::replace(node, Node::Leaf(pane)));
        let leaf = Box::new(Node::Leaf(pane));
        let (a, b) = if self.first { (leaf, other) } else { (other, leaf) };
        *node = Node::Split { axis: self.axis, ratio: self.ratio, expanded: self.expanded, a, b };
    }
}

impl Place {
    fn panes(&self) -> Vec<PaneId> {
        match self {
            Self::Tab(tab) => tab.root.panes(),
            Self::Split { pane, .. } | Self::Floating(pane) => vec![*pane],
        }
    }
}

impl App {
    fn can_undo_pane(&self, pane: PaneId) -> bool {
        self.config.terminal.undo_close_seconds > 0 && !self.multiplexers.routes.contains_key(&pane)
            && self.panes.get(&pane).is_some_and(|p| p.exited.is_none() && !p.task_paused && !p.profile.viewer
                && (p.pid.is_some() || !p.profile.is_local() && p.pending.is_none()))
    }

    fn keep_closed(&mut self, index: usize, place: Place) {
        self.undo_pressed = false;
        let until = self.clock() + Duration::from_secs(u64::from(self.config.terminal.undo_close_seconds));
        for pane in place.panes() {
            if self.files.as_ref().is_some_and(|f| f.pane == pane) { self.close_files(); }
            if self.search.as_ref().is_some_and(|s| s.pane == pane) { self.close_search(); }
            if self.copy_mode.is_some_and(|mode| mode.pane == pane) { self.stop_copy_mode(false); }
            if let Some(editor) = &mut self.paste_editor { editor.targets.retain(|target| target.pane != pane); }
        }
        self.paste_editor.take_if(|editor| editor.targets.is_empty());
        self.drag = Drag::None;
        self.hover_link = None;
        self.pending_closes.push(Pending { until, index, workspace: self.workspace.clone(), place });
        self.dirty = true;
        self.schedule_timer();
    }

    pub(crate) fn close_user_tab(&mut self, index: usize) {
        let tab = &self.tabs[index];
        if !tab.root.panes().iter().any(|&id| self.can_undo_pane(id)) {
            return self.close_tab(index);
        }
        let tab = self.tabs.remove(index);
        self.mru.remove(tab.key);
        self.keep_closed(index, Place::Tab(tab));
        self.after_tab_removed(index);
    }

    pub(crate) fn close_user_pane(&mut self, pane: PaneId) {
        if !self.can_undo_pane(pane) { return self.close_pane(pane); }
        if self.floating.is_some_and(|f| f.pane == pane) {
            self.floating = None;
            return self.keep_closed(self.active, Place::Floating(pane));
        }
        let Some(index) = self.tabs.iter().position(|tab| tab.root.contains(pane)) else { return self.close_pane(pane) };
        let tab = &mut self.tabs[index];
        let Some(slot) = Slot::find(&tab.root, pane) else { return self.close_user_tab(index) };
        let key = tab.key;
        tab.remove_leaf(pane);
        self.keep_closed(index, Place::Split { key, pane, slot });
    }

    pub(crate) fn undo_close(&mut self) -> bool {
        self.undo_pressed = false;
        self.expire_closed(self.clock());
        let Some(pending) = self.pending_closes.pop() else { return false };
        let workspace = match &pending.place {
            Place::Split { key, .. } if self.tabs.iter().any(|t| t.key == *key) => None,
            Place::Split { key, .. } if self.workspaces.iter().any(|w| w.tabs.iter().any(|t| t.key == *key)) =>
                self.workspaces.iter().position(|w| w.tabs.iter().any(|t| t.key == *key)),
            _ if self.workspace != pending.workspace => self.workspaces.iter().position(|w| w.name == pending.workspace),
            _ => None,
        };
        if let Some(index) = workspace { self.switch_workspace(index); }
        self.overlay = None;
        self.menu = None;
        self.dirty = true;
        let tab = match pending.place {
            Place::Tab(tab) => tab,
            Place::Floating(pane) if self.floating.is_none() => {
                self.floating = Some(crate::floating::Floating { pane, visible: true });
                return true;
            }
            Place::Floating(pane) => Tab::new(Node::Leaf(pane), pane),
            Place::Split { key, pane, slot } => {
                if let Some(index) = self.tabs.iter().position(|t| t.key == key) {
                    self.activate(index);
                    let tab = &mut self.tabs[index];
                    slot.restore(&mut tab.root, pane);
                    tab.zoomed = None;
                    self.focus_pane(pane);
                    return true;
                }
                Tab::new(Node::Leaf(pane), pane)
            }
        };
        self.hide_floating();
        let boundary = self.tabs.partition_point(|t| t.pinned);
        let index = if tab.pinned { pending.index.min(boundary) } else { pending.index.max(boundary).min(self.tabs.len()) };
        let key = tab.key;
        self.tabs.insert(index, tab);
        self.activate(index);
        self.mru.visit(key);
        true
    }

    pub(crate) fn expire_closed(&mut self, now: Instant) {
        let mut i = 0;
        let mut expired = false;
        while i < self.pending_closes.len() {
            if self.pending_closes[i].until > now { i += 1; continue; }
            let pending = self.pending_closes.remove(i);
            let snapshot = match &pending.place { Place::Tab(tab) => self.capture_tab(tab, false), _ => None };
            if let Some(state) = snapshot {
                let history = if pending.workspace == self.workspace { Some(&mut self.closed_tabs) }
                    else { self.workspaces.iter_mut().find(|w| w.name == pending.workspace).map(|w| &mut w.closed_tabs) };
                if let Some(history) = history {
                    if history.len() >= CLOSED_TABS { history.remove(0); }
                    history.push(state);
                }
            }
            for pane in pending.place.panes() { self.release_pane(pane); }
            expired = true;
        }
        if expired {
            self.dirty = true;
            self.close_window_if_no_tabs();
        }
    }

    pub fn restart_panes(&self) -> std::collections::HashSet<PaneId> {
        let mut keep: std::collections::HashSet<_> = self.panes.keys().copied().collect();
        for pending in &self.pending_closes {
            for pane in pending.place.panes() { keep.remove(&pane); }
        }
        keep
    }

    pub(crate) fn awaiting_undo(&self, pane: PaneId) -> bool {
        self.pending_closes.iter().any(|pending| match &pending.place {
            Place::Tab(tab) => tab.root.contains(pane),
            Place::Split { pane: id, .. } | Place::Floating(id) => *id == pane,
        })
    }

    pub(crate) fn saved_closed_tabs(&self) -> Vec<TabState> {
        let mut saved = self.closed_tabs.clone();
        saved.extend(self.pending_closes.iter().filter(|p| p.workspace == self.workspace).filter_map(|p| match &p.place {
            Place::Tab(tab) => self.capture_tab(tab, false),
            _ => None,
        }));
        saved.drain(..saved.len().saturating_sub(CLOSED_TABS));
        saved
    }

    pub(crate) fn undo_toast_rect(&self, now: Instant) -> Option<(Rect, Rect)> {
        if !self.pending_closes.iter().any(|p| now < p.until) || self.pointer_owner() != crate::pointer::Owner::Base { return None; }
        let r = self.chrome.content;
        let s = self.ui();
        let w = (202.0 * s).min(r.w);
        let h = (44.0 * s).min(r.h);
        let frame = Rect::new(r.x + (r.w - w) * 0.5, (r.y + 12.0 * s).min(r.bottom() - h), w, h).snap();
        let pad = (7.0 * s).min(h / 4.0).min(w / 4.0);
        let width = (98.0 * s).min(w - pad * 2.0);
        let button = Rect::new(frame.right() - pad - width, frame.y + pad, width, frame.h - pad * 2.0).snap();
        Some((frame, button))
    }

    pub(crate) fn undo_hit(&self, x: f32, y: f32) -> bool {
        self.undo_toast_rect(self.clock()).is_some_and(|(_, button)| button.contains(x, y))
    }
}

#[cfg(test)]
#[path = "../test/undo_close.rs"]
mod tests;
