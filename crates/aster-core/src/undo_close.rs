#[cfg(test)]
thread_local! { pub(crate) static PENDING_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

use crate::app::{App, Tab, CLOSED_TABS, Drag};
use crate::panes::{Axis, Node, PaneId};
use crate::session::TabState;
use aster_gfx::render::Rect;
use std::time::{Duration, Instant};

const UNDO_TOAST: Duration = Duration::from_secs(2);

pub(crate) struct Pending {
    pub until: Instant,
    pub(crate) toast_until: Option<Instant>,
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
        let now = self.clock();
        let until = now + Duration::from_secs(u64::from(self.config.terminal.undo_close_seconds));
        let toast_until = Some(until.min(now + UNDO_TOAST));
        for pane in place.panes() {
            if self.files.as_ref().is_some_and(|f| f.pane == pane) { self.close_files(); }
            if self.search.as_ref().is_some_and(|s| s.pane == pane) { self.close_search(); }
            if self.copy_mode.is_some_and(|mode| mode.pane == pane) { self.stop_copy_mode(false); }
            self.remove_paste_target(pane);
        }
        self.drag = Drag::None;
        self.hover_link = None;
        self.pending_closes.push(Pending { until, toast_until, index, workspace: self.workspace.clone(), place });
        self.dirty = true;
        self.schedule_timer();
    }

    pub(crate) fn close_user_tab(&mut self, index: usize) {
        let tab = &self.tabs[index];
        if !tab.root.panes().iter().any(|&id| self.can_undo_pane(id)) {
            return self.close_tab(index);
        }
        let mut tab = self.tabs.remove(index);
        tab.command_watch.rearm(self.clock());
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
        tab.exclude_output_panes(&self.panes, [pane]);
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
                    tab.include_output_tree(&self.panes, &Node::Leaf(pane));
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
        self.schedule_timer();
        true
    }

    pub(crate) fn expire_closed(&mut self, now: Instant) {
        let mut i = 0;
        let mut expired = false;
        while i < self.pending_closes.len() {
            self.dirty |= self.pending_closes[i].toast_until.take_if(|due| *due <= now).is_some();
            if self.pending_closes[i].until > now { i += 1; continue; }
            let pending = self.pending_closes.remove(i);
            let snapshot = match &pending.place { Place::Tab(tab) => self.capture_tab(tab, false), _ => None };
            if let Some(state) = snapshot {
                if pending.workspace == self.workspace {
                    self.push_closed_tab(state);
                } else if let Some(history) = self.workspaces.iter_mut().find(|w| w.name == pending.workspace).map(|w| &mut w.closed_tabs) {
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

    pub(crate) fn rename_workspace(&mut self, old: Option<String>, name: &str) {
        let target = if old == self.workspace { &mut self.workspace }
            else if let Some(w) = self.workspaces.iter_mut().find(|w| w.name == old) { &mut w.name }
            else { return };
        *target = Some(name.into());
        for pending in &mut self.pending_closes {
            if pending.workspace == old { pending.workspace.clone_from(target); }
        }
        self.dirty = true;
    }

    pub(crate) fn discard_pending_workspace(&mut self, name: &Option<String>) {
        let mut panes = Vec::new();
        self.pending_closes.retain(|pending| {
            if &pending.workspace != name { return true; }
            panes.extend(pending.place.panes());
            false
        });
        for pane in panes { self.release_pane(pane); }
    }

    pub(crate) fn pending_by_workspace(&self) -> std::collections::HashMap<Option<&str>, Vec<&Tab>> {
        let mut grouped = std::collections::HashMap::new();
        for pending in self.pending_closes.iter().rev() {
            #[cfg(test)]
            PENDING_VISITS.set(PENDING_VISITS.get() + 1);
            if let Place::Tab(tab) = &pending.place {
                grouped.entry(pending.workspace.as_deref()).or_insert_with(Vec::new).push(tab);
            }
        }
        grouped
    }

    pub(crate) fn saved_closed_tabs(&self, tabs: Option<&Vec<&Tab>>, history: &[TabState]) -> Vec<TabState> {
        let pending = tabs.into_iter().flatten().filter_map(|tab| self.capture_tab(tab, false));
        let mut saved: Vec<_> = pending.chain(history.iter().rev().cloned()).take(CLOSED_TABS).collect();
        saved.reverse();
        saved
    }

    pub(crate) fn undo_toast_rect(&self, now: Instant) -> Option<(Rect, Rect)> {
        let pending = self.pending_closes.last()?;
        if now >= pending.until || self.pointer_owner() != crate::pointer::Owner::Base { return None; }
        if !self.undo_pressed && pending.toast_until.is_none_or(|due| now >= due) { return None; }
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
