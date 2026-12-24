use crate::app::{App, Effect};
use crate::close::{command_probe_id, CloseConfirm, CloseTarget};
use crate::input::{Key, Mods};
use crate::panes::PaneId;
use aster_gfx::render::Rect;

pub(crate) struct Rename {
    pub pane: PaneId,
    pub text: String,
}

pub(crate) struct ProfileProbe {
    pub request: u64,
    pub pane: PaneId,
    pub target: CloseTarget,
    answered: bool,
}

impl App {
    pub(crate) fn pane_header(&self, pane: PaneId, rect: Rect) -> Rect {
        if let Some((_, header)) = self.layout.stack_headers.iter().find(|(id, _)| *id == pane) {
            return Rect::new(rect.x, rect.y, rect.w, header.h.min(rect.h));
        }
        let shown = self.panes.get(&pane).is_some_and(|p| {
            self.config.appearance.pane_titles || p.read_only || p.logging || !p.tab_rule.header.is_empty() || self.running_macro.as_ref().is_some_and(|run| run.pane == Some(pane)) || (self.key_table.is_some() && self.tab_bar_hidden() && self.focused_pane() == Some(pane)) || self.inspectors.contains_key(&pane) || p.name.is_some() || self.can_rerun_task(pane) || self.pane_rename.as_ref().is_some_and(|edit| edit.pane == pane)
        });
        let base = if self.ssh_toolbar_visible(pane, rect) { 30.0 } else if shown { 24.0 } else { 0.0 };
        let height = (base * self.ui()).round().min((rect.h / 2.0).floor());
        Rect::new(rect.x, rect.y, rect.w, height)
    }

    pub(crate) fn task_rerun_button(&self, pane: PaneId, rect: Rect) -> Option<Rect> {
        let s = self.ui();
        if !self.can_rerun_task(pane) || rect.w < 132.0 * s || rect.h < 50.0 * s { return None; }
        let header = self.pane_header(pane, rect);
        Some(Rect::new(header.right() - 110.0 * s, header.y + 2.0 * s, 106.0 * s, header.h - 4.0 * s).snap())
    }

    pub(crate) fn task_shell_button(&self, pane: PaneId, rect: Rect) -> Option<Rect> {
        let s = self.ui();
        let rerun = self.task_rerun_button(pane, rect)?;
        (rect.w >= 288.0 * s).then(|| Rect::new(rerun.x - 143.0 * s, rerun.y, 139.0 * s, rerun.h).snap())
    }

    pub(crate) fn macro_chip(&self, pane: PaneId, rect: Rect) -> Option<Rect> {
        self.running_macro.as_ref().filter(|r| r.pane == Some(pane))?;
        let header = self.pane_header(pane, rect);
        let end = self.inspector_buttons(pane, rect).map(|r| r[0].x).or_else(|| self.ssh_toolbar(pane, rect).map(|bar| bar.left()))
            .or_else(|| self.task_shell_button(pane, rect).or_else(|| self.task_rerun_button(pane, rect)).map(|r| r.x)).unwrap_or(header.right());
        let w = (144.0 * self.ui()).min((end - header.x).max(0.0) * 0.65);
        Some(Rect::new(end - w, header.y + self.ui(), w, (header.h - 2.0 * self.ui()).max(0.0)))
    }

    pub(crate) fn task_rerun_at(&self, x: f32, y: f32) -> Option<PaneId> {
        let (pane, rect) = self.pane_at(x, y)?;
        self.task_rerun_button(pane, rect)?.contains(x, y).then_some(pane)
    }

    pub(crate) fn pane_terminal_rect(&self, pane: PaneId, rect: Rect) -> Rect {
        let height = self.pane_header(pane, rect).h;
        Rect::new(rect.x, rect.y + height, rect.w, rect.h - height)
    }

    pub(crate) fn pane_header_at(&self, x: f32, y: f32) -> Option<PaneId> {
        let (pane, rect) = self.pane_at(x, y)?;
        self.pane_header(pane, rect).contains(x, y).then_some(pane)
    }

    pub(crate) fn start_pane_rename(&mut self, pane: PaneId) {
        if let Some(p) = self.panes.get(&pane) {
            self.pane_rename = Some(Rename { pane, text: p.name.clone().unwrap_or_default() });
            self.dirty = true;
        }
    }

    pub(crate) fn commit_pane_rename(&mut self) {
        let Some(edit) = self.pane_rename.take() else { return };
        if let Some(p) = self.panes.get_mut(&edit.pane) {
            let text = edit.text.trim();
            p.name = (!text.is_empty()).then(|| text.to_owned());
        }
        self.dirty = true;
    }

    pub(crate) fn pane_rename_key(&mut self, key: Key, mods: Mods) {
        let Some(edit) = self.pane_rename.as_mut() else { return };
        self.dirty = true;
        match key {
            Key::Enter | Key::Tab => self.commit_pane_rename(),
            Key::Escape => self.pane_rename = None,
            Key::Backspace if mods.ctrl => edit.text.clear(),
            Key::Backspace => {
                edit.text.pop();
            }
            Key::Char('V') if mods.ctrl => self.request_paste(),
            _ => {}
        }
    }

    pub(crate) fn pane_rename_text(&mut self, text: &str) {
        if let Some(edit) = self.pane_rename.as_mut() {
            edit.text.extend(text.chars().filter(|c| !c.is_control()));
            self.dirty = true;
        }
    }

    pub(crate) fn request_pane_profile(&mut self, pane: PaneId, profile: String) {
        self.request_pane_change(pane, CloseTarget::PaneProfile(pane, profile));
    }

    pub(crate) fn request_pane_change(&mut self, pane: PaneId, target: CloseTarget) {
        let Some(old) = self.panes.get(&pane).filter(|_| self.focused_pane() == Some(pane)) else { return };
        let pid = old.pid.filter(|&pid| pid != 0 && old.exited.is_none() && self.config.terminal.confirm_close);
        self.pane_profile_probe = None;
        if self.config.ssh.warn_on_close && old.exited.is_none() && old.profile.ssh.is_some() {
            self.close_confirm = Some(CloseConfirm { target, programs: Vec::new(), ssh: true, button: 0, heading: Vec::new(), opened_at: self.clock() });
            self.dirty = true;
            return;
        }
        if let Some(pid) = pid {
            let request = command_probe_id();
            self.pane_profile_probe = Some(ProfileProbe { request, pane, target, answered: false });
            self.push(Effect::ProbeCommand { request, pids: vec![pid] });
            self.dirty = true;
        } else {
            self.close_now(target);
        }
    }

    pub(crate) fn finish_pane_profile_probe(&mut self, request: u64, busy: Option<bool>) -> bool {
        let Some(probe) = self.pane_profile_probe.take_if(|probe| probe.request == request) else { return false };
        self.dirty = true;
        if self.focused_pane() != Some(probe.pane) || self.close_confirm.is_some() || self.overlay.is_some() {
            return true;
        }
        if busy == Some(false) || self.panes.get(&probe.pane).is_some_and(|p| p.exited.is_some()) {
            self.close_now(probe.target);
        } else {
            let menu = self.menu.take();
            if !self.claim_prompt() {
                self.menu = menu;
                self.pane_profile_probe = Some(ProfileProbe { answered: true, ..probe });
                return true;
            }
            self.commit_pane_rename();
            self.close_confirm = Some(CloseConfirm { target: probe.target, programs: Vec::new(), ssh: false, button: 0, heading: Vec::new(), opened_at: self.clock() });
            self.guard_prompt(crate::pointer::Owner::Close);
            self.dirty = true;
        }
        true
    }

    pub(crate) fn resume_pane_profile_probe(&mut self) {
        let request = self.pane_profile_probe.as_ref().filter(|probe| probe.answered).map(|probe| probe.request);
        if let Some(request) = request { self.finish_pane_profile_probe(request, None); }
    }

    pub(crate) fn replace_pane_profile(&mut self, pane: PaneId, id: &str) {
        let Some(profile) = self.profiles.iter().find(|profile| profile.id == id && profile.layout.is_none()).cloned() else { return };
        self.replace_pane_with(pane, profile);
        self.note_recent(id);
    }

    pub(crate) fn replace_pane_with(&mut self, pane: PaneId, profile: crate::profile::Profile) {
        if self.multiplexers.routes.contains_key(&pane) { return; }
        let Some(index) = self.tabs.iter().position(|tab| tab.root.contains(pane)) else { return };
        let Some(old) = self.panes.get(&pane) else { return };
        let name = old.name.clone();
        let new = self.new_pane_in(profile, None);
        self.panes.get_mut(&new).unwrap().name = name;
        self.forget_output_watch_pane(pane);
        let tab = &mut self.tabs[index];
        tab.root.replace_pane(pane, new);
        if tab.focus == pane {
            tab.focus = new;
        }
        if tab.zoomed == Some(pane) {
            tab.zoomed = Some(new);
        }
        self.update_pane_references(pane, new);
        self.release_pane(pane);
        self.prompt_pending_serial();
        self.dirty = true;
    }
}

#[cfg(test)]
#[path = "../test/pane_header.rs"]
mod tests;
