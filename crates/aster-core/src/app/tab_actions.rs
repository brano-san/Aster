use crate::input::Preedit;
use crate::panes::{Layout, Node, PaneId};
use crate::profile::Profile;
use super::{SETTINGS_PANE, TOAST, Effect, Tab, Drag, App};

impl App {
    pub(crate) fn close_tab_asking(&mut self, index: usize) {
        if let Some(rep) = self.tabs.get(index).map(|t| t.focus) {
            self.request_close(crate::close::CloseTarget::Tabs(vec![rep]));
        }
    }

    pub fn open_default_tab(&mut self) {
        if let Some(source) = self.focused_pane().and_then(|p| self.mux_source(p)) { self.effects.push(Effect::Write {pane:source,origin:None,bytes:b"new-window\n".to_vec()}); return; }
        let local_default = self.workspace_info.default_profile.as_ref().and_then(|id| self.profiles.iter().find(|p| &p.id == id)).cloned();
        if let Some(p) = local_default.or_else(|| self.default_profile()) {
            self.open_tab(p);
        }
    }

    pub fn open_fixture_recording_tab(&mut self) {
        let before = self.tabs.len();
        self.open_default_tab();
        if self.tabs.len() > before {
            for pane in self.tabs[self.active].root.panes() {
                if let Some(terminal) = self.terminal(pane) {
                    terminal.lock().enable_fixture_recording();
                }
            }
        }
    }

    pub fn open_tab(&mut self, profile: Profile) {
        let effective = crate::profile::effective(&profile, &self.config);
        let (cwd, lookup) = if effective.cwd.is_some() { (None, None) } else { self.inherited_folder(&effective) };
        self.insert_tab_in_folder(profile, cwd, lookup);
    }

    pub(crate) fn update_pane_references(&mut self, old: PaneId, new: PaneId) {
        for reference in [&mut self.current_tab, &mut self.last_tab] {
            if *reference == Some(old) {
                *reference = Some(new);
            }
        }
    }

    pub(crate) fn remember_tab_origin(&mut self, pane: PaneId) {
        self.last_tab = Some(pane);
        self.current_tab = Some(pane);
    }

    pub(crate) fn remove_tab(&mut self, index: usize) {
        if self.close_mux_window(self.tabs[index].key) { return; }
        if let Some(state) = self.tab_state(index) {
            self.push_closed_tab(state);
        }
        let tab = self.tabs.remove(index);
        self.mru.remove(tab.key);
        for id in tab.root.panes() {
            self.release_pane(id);
        }
        self.after_tab_removed(index);
    }

    pub(crate) fn after_tab_removed(&mut self, index: usize) {
        self.cancel_tab_interactions();
        if self.tabs.is_empty() {
            if !self.close_window_if_no_tabs() {
                self.active = 0;
                self.mru.cancel();
                self.start_selected = 0;
                self.current_tab = None;
                self.drag = Drag::None;
                self.layout = Layout::default();
                self.chrome.tabs.clear();
                self.hover_link = None;
                self.close_overlay();
                self.close_confirm = None;
                self.paste_confirm = None;
                self.close_files();
                self.close_search();
                self.rename = None;
                self.menu = None;
                self.settings = None;
                self.settings_stash = None;
                self.tab_toast = None;
                self.broadcast = None;
            }
            self.dirty = true;
            return;
        }
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.dirty = true;
    }

    pub fn close_tab(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.remove_tab(index);
        }
    }

    pub fn close_all(&mut self) {
        self.pending_closes.clear();
        self.multiplexers = Default::default();
        self.session_search = Default::default();
        self.cancel_quick_selection();
        self.effects.extend(self.panes.iter().filter(|(_, p)| p.exited.is_none()).map(|(&pane, p)| Effect::Kill { pane, host_id: p.host_id }));
        self.panes.clear();
        self.floating = None;
        self.ssh_auth.clear();
        self.ssh_forwards.clear();
        self.ssh_forward_form = None;
        self.background_launches.clear();
        self.tabs.clear();
        self.workspace = None;
        self.workspace_info = Default::default();
        self.workspaces.clear();
    }

    pub(crate) fn replace_workspace(&mut self, mut next: crate::workspaces::Workspace) -> crate::workspaces::Workspace {
        self.mru.cancel();
        std::mem::swap(&mut self.workspace, &mut next.name);
        std::mem::swap(&mut self.workspace_info, &mut next.info);
        std::mem::swap(&mut self.tabs, &mut next.tabs);
        std::mem::swap(&mut self.active, &mut next.active);
        std::mem::swap(&mut self.closed_tabs, &mut next.closed_tabs);
        std::mem::swap(&mut self.mru, &mut next.mru);
        std::mem::swap(&mut self.last_tab, &mut next.last_tab);

        self.current_tab = self.focused_pane();
        self.overlay = None;
        self.session_search = Default::default();
        self.cancel_quick_selection();
        self.close_search();
        self.close_files();
        self.stop_rearranging();
        self.blur_sidebar();
        self.config_editor.cancel_paste();
        if let Some(page) = self.settings.as_mut() {
            page.cancel_vault_input();
        }
        self.settings = None;
        self.settings_stash = None;
        self.rename = None;
        self.pane_rename = None;
        self.pane_profile_probe = None;
        self.ssh_forward_form = None;
        self.paste_confirm = None;
        self.close_confirm = None;
        self.paste_editor = None;
        self.menu = None;
        self.broadcast = None;
        self.drag = Drag::None;
        self.last_click = None;
        self.layout = Layout::default();
        self.chrome.tabs.clear();
        self.tab_strip = Default::default();
        self.hover_link = None;
        self.preedit = Preedit::default();
        self.start_selected = 0;
        self.reset_animations();
        self.track_tab();
        self.prompt_pending_serial();
        next
    }

    pub fn activate(&mut self, index: usize) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.activity.visit();
            if tab.command_watch == crate::close::CommandWatch::Finished {
                tab.command_watch = Default::default();
                self.dirty = true;
            }
        }
        if index < self.tabs.len() && index != self.active {
            self.menu = None;
            self.reset_shortcut();
            if self.global_transfers_open() && self.files.is_some() { self.close_files(); }
            self.active = index;
            self.mru.visit(self.tabs[index].key);
            self.overlay = None;
            self.cancel_scheme_preview();
            self.session_search = Default::default();
            self.cancel_quick_selection();
            self.update_announcer(self.clock());
            self.reset_blink();
            self.dirty = true;
        }
    }

    pub(super) fn cycle(&mut self, delta: isize) {
        let n = self.tabs.len() as isize;
        if n == 0 {
            return;
        }
        let next = self.active as isize + delta;
        let next = if self.config.appearance.cycle_tabs { next.rem_euclid(n) } else { next.clamp(0, n - 1) };
        self.activate(next as usize);
    }

    pub(super) fn move_tab(&mut self, delta: isize) {
        let to = self.active as isize + delta;
        if to >= 0 && self.can_move_tab(self.active, to as usize) {
            self.tabs.swap(self.active, to as usize);
            self.active = to as usize;
            self.dirty = true;
        }
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub(crate) fn track_tab(&mut self) {
        if !self.rearranging() {
            self.stop_rearranging();
        }
        let focused = self.focused_pane();
        if self.copy_mode.is_some_and(|mode| Some(mode.pane) != focused) { self.stop_copy_mode(false); }
        self.pane_rename.take_if(|edit| focused != Some(edit.pane));
        self.pane_profile_probe.take_if(|probe| focused != Some(probe.pane));
        if let Some(tab) = self.tabs.get_mut(self.active) {
            self.mru.visit(tab.key);
            tab.activity.visit();
        }
        let on = self.tabs.get(self.active).is_some_and(|t| t.focus == SETTINGS_PANE);
        if on && self.settings.is_none() {
            self.restore_settings_page();
            self.dirty = true;
        } else if !on && self.settings.is_some() {
            self.config_editor.cancel_paste();
            if let Some(page) = self.settings.as_mut() {
                page.cancel_vault_input();
            }
            self.settings_stash = self.settings.take();
            self.dirty = true;
        }
        if !self.tabs.iter().any(|t| t.focus == SETTINGS_PANE) {
            self.settings_stash = None;
        }
        let current = self.tabs.get(self.active).map(|t| t.focus);
        let same = match (current, self.current_tab) {
            (Some(now), Some(before)) => self.tabs[self.active].root.contains(before) || now == before,
            (now, before) => now == before,
        };
        if !same && (self.animations() || self.window_frame() == crate::config::WindowFrame::None) && self.tab_bar_hidden() && self.tabs.len() > 1 && self.current_tab.is_some() {
            let title = format!("{} / {}  {}", self.active + 1, self.tabs.len(), self.tab_title(self.active));
            self.tab_toast = Some(crate::notices::Toast::new(title, self.clock(), TOAST, true));
            self.dirty = true;
        }
        if !same {
            if let Some(before) = self.current_tab.filter(|p| self.panes.contains_key(p)) {
                self.last_tab = Some(before);
            }
        }
        if current != self.current_tab {
            self.sync_files_only();
            self.prompt_pending_serial();
            self.current_tab = current;
        }
    }

    pub(super) fn explode_tab(&mut self) {
        if self.tabs.get(self.active).is_some_and(|t| self.multiplexers.routes.contains_key(&t.focus)) { return; }
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let panes = tab.root.panes();
        let Some((&first, rest)) = panes.split_first() else { return };
        if rest.is_empty() {
            return;
        }
        let (focus, color, pinned) = (tab.focus, tab.color.clone(), tab.pinned);
        tab.exclude_output_panes(&self.panes, rest.iter().copied());
        tab.root = Node::Leaf(first);
        tab.focus = first;
        tab.zoomed = None;
        let at = self.active;
        for (i, &id) in rest.iter().enumerate() {
            self.tabs.insert(at + 1 + i, Tab { color: color.clone(), pinned, ..Tab::new(Node::Leaf(id), id) });
        }
        self.active = at + panes.iter().position(|p| *p == focus).unwrap_or(0);
        self.dirty = true;
    }

    pub(super) fn combine_tabs(&mut self) {
        if self.tabs.iter().any(|t| self.multiplexers.routes.contains_key(&t.focus)) { return; }
        if self.tabs.iter().filter(|t| t.focus != SETTINGS_PANE).count() < 2 {
            return;
        }
        let active = self.tabs.get(self.active).map(|t| t.focus).filter(|f| *f != SETTINGS_PANE);
        let (settings, terminals): (Vec<Tab>, Vec<Tab>) = std::mem::take(&mut self.tabs).into_iter().partition(|t| t.focus == SETTINGS_PANE);
        let focus = active.unwrap_or(terminals[0].focus);
        let mut tabs = terminals.into_iter();
        let Some(first) = tabs.next() else { return };
        let mut combined = first;
        for tab in tabs.as_slice() {
            combined.include_output_tree(&self.panes, &tab.root);
        }
        combined.root = Node::combine_tabs(combined.root, tabs.map(|tab| tab.root));
        combined.focus = focus;
        combined.zoomed = None;
        self.tabs = std::iter::once(combined).chain(settings).collect();
        self.tabs.sort_by_key(|t| !t.pinned);
        self.active = self.tabs.iter().position(|t| t.focus == focus).unwrap_or(0);
        self.dirty = true;
    }

    pub(super) fn toggle_last_tab(&mut self) {
        let Some(last) = self.last_tab else { return };
        if let Some(index) = self.tabs.iter().position(|t| t.root.contains(last)) {
            self.activate(index);
        }
    }

    pub(super) fn reopen_tab(&mut self) {
        if !self.undo_close() { self.reopen_closed_tab(0); }
    }

    pub(crate) fn reopen_closed_tab(&mut self, n: usize) {
        let Some(index) = self.closed_tabs.len().checked_sub(1).and_then(|last| last.checked_sub(n)) else { return };
        let state = self.closed_tabs.remove(index);
        let root = self.build(&state.root);
        let order = root.panes();
        let focus = order.get(state.focus).or(order.first()).copied().unwrap_or(0);
        let at = self.tab_insert_index(state.pinned);
        self.tabs.insert(at, Tab { title: state.title, color: state.color, pinned: state.pinned, ..Tab::new(root, focus) });
        self.active = at;
        self.overlay = None;
        self.dirty = true;
    }

    pub(super) fn open_admin_tab(&mut self, mut profile: Profile) {
        let local = profile.is_local();
        if !self.can_elevate || !local {
            return;
        }
        profile.elevated = true;
        self.open_tab(profile);
    }
}
