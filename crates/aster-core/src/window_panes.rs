use crate::app::{App, Effect, Tab, TOAST};
use crate::i18n::{t, tf};
use crate::overlay::{OverlayKind, Pick};
use crate::panes::{Node, PaneId};

macro_rules! pane_maps {
    ($each:ident) => {
        $each! { offers ssh_auth ssh_host_keys ssh_status ssh_forwards last_dirs git_status command_bookmarks saved_files git_views hook_previews }
    };
}
pub(crate) use pane_maps;

impl App {
    pub fn active_title(&self) -> String {
        let mut title = String::new();
        self.write_window_title(&mut title);
        title
    }

    pub(crate) fn request_pane_windows(&mut self) {
        if let Some(pane) = self.focused_pane().filter(|p| !self.mux_owns_pane(*p) && self.panes.contains_key(p) && self.tabs.iter().any(|t| t.root.contains(*p))) {
            self.push(Effect::ListPaneWindows(pane));
        }
    }

    pub fn pane_windows(&mut self, pane: PaneId, windows: Vec<(u64, String)>) {
        if !self.panes.contains_key(&pane) || self.mux_owns_pane(pane) { return; }
        self.open_overlay(OverlayKind::PaneWindows(pane));
        let rows = std::iter::once(Pick { label: t("New window").into(), value: "new".into(), ..Default::default() })
            .chain(windows.into_iter().map(|(id, title)| Pick { label: tf("Window {number}", &[("number", &id.to_string())]), hint: title,
                value: id.to_string(), ..Default::default() })).collect();
        self.overlay.as_mut().unwrap().replace_results(rows);
    }

    pub fn pane_move_failed(&mut self) { self.toast(t("The pane or destination window is no longer available").into(), TOAST); }

    pub fn move_live_pane(&mut self, pane: PaneId, dest: &mut App) -> bool {
        if self.mux_owns_pane(pane) { return false; }
        let Some(index) = self.tabs.iter().position(|tab| tab.root.contains(pane)) else { return false };
        if dest.panes.contains_key(&pane) || dest.closing.is_some() || self.closing.is_some() { return false; }
        if !self.panes.contains_key(&pane) { return false; }
        if self.tabs[index].root != Node::Leaf(pane) {
            self.tabs[index].exclude_output_panes(&self.panes, [pane]);
        }
        self.move_managed_resume(pane, dest);
        self.move_viewer_requests(pane, dest);
        self.move_clipboard_requests(pane, dest);
        self.cancel_tab_interactions();
        dest.cancel_tab_interactions();
        let tab = if self.tabs[index].root == Node::Leaf(pane) {
            let mut tab = self.tabs.remove(index);
            tab.command_watch.rearm(dest.clock());
            self.mru.remove(tab.key);
            if self.active >= self.tabs.len() || index < self.active { self.active = self.active.saturating_sub(1); }
            tab
        } else {
            self.tabs[index].remove_leaf(pane);
            Tab::new(Node::Leaf(pane), pane)
        };
        if self.background_launches.contains(&pane) { dest.background_launches.push(pane); }
        self.forget_pane_refs(pane);
        let mut item = self.panes.remove(&pane).unwrap();
        self.move_group_launch(pane, &mut item);
        self.transfer_events(&item.route, pane, dest);
        item.status = Default::default();
        item.row_cache = Default::default();
        item.screen_mask = Default::default();
        item.highlight_cache = Default::default();
        item.decoration_text = Default::default();
        macro_rules! move_entries {
            ($($field:ident)*) => { $(if let Some(entry) = self.$field.remove(&pane) { dest.$field.insert(pane, entry); })* };
        }
        pane_maps!(move_entries);
        self.move_prompt(pane, dest);
        if self.viewer_reads.remove(&pane) { dest.viewer_reads.insert(pane); }
        if let Some(viewer) = self.file_viewers.remove(&pane) {
            if matches!(&*viewer.document, crate::file_viewer::Document::Image(_)) {
                self.released_viewer_images.push(crate::file_viewer::Viewer::image_key(pane));
            }
            dest.file_viewers.insert(pane, viewer);
        }
        self.transfers.move_to(pane, &mut dest.transfers);
        if self.workspace_dirs.remove(&pane) { dest.workspace_dirs.insert(pane); }
        dest.panes.insert(pane, item);
        self.show_next_clipboard_write();
        dest.show_next_clipboard_write();
        let at = dest.tab_insert_index(tab.pinned);
        dest.mru.visit(tab.key);
        if !dest.tabs.is_empty() && at <= dest.active { dest.active += 1; }
        dest.tabs.insert(at, tab);
        dest.activate(at);
        dest.schedule_timer();
        self.track_tab();
        dest.track_tab();
        dest.overlay = None;
        self.overlay = None;
        self.close_window_if_no_tabs();
        self.dirty = true;
        dest.dirty = true;
        (dest.wake)();
        true
    }
}

#[cfg(test)]
#[path = "../test/window_panes.rs"]
mod tests;
