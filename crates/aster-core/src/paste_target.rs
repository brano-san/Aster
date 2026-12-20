use crate::app::{App, Effect, PaneTransfer};
use crate::input::PasteTarget;
use crate::panes::PaneId;
use crate::primary_selection::Field;
use crate::profile::InputMode;
use aster_vt::TermMode;
use std::collections::VecDeque;

#[derive(PartialEq, Eq)]
enum Destination {
    Field(Field, Option<std::mem::Discriminant<crate::files::Prompt>>),
    Parameter(crate::ui_target::Target<usize, std::time::Instant>),
    Palette(crate::overlay::OverlayKind, std::time::Instant),
    Forward(PaneId, usize),
    Sidebar(bool, crate::profile_sidebar::Focus),
    Transfer(PaneTransfer),
    Vault(u64, usize),
    Auth(u64, usize),
    Config(crate::config_editor::Side),
    Editor(u64, usize),
    Terminal(Vec<Recipient>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Recipient {
    pub pane: PaneId,
    generation: u64,
    input: InputMode,
    bracketed: bool,
    alternate: bool,
    read_only: bool,
}

#[derive(PartialEq, Eq)]
struct Focus {
    tab: Option<u64>,
    pane: Option<(PaneId, u64)>,
    destination: Destination,
}

#[derive(Default)]
pub(crate) struct Requests {
    next: u64,
    focus: Option<Focus>,
    pending: VecDeque<(u64, Option<PasteTarget>)>,
}

impl App {
    pub(crate) fn session_targets(&self) -> Vec<(PaneId, u64)> {
        self.paste_targets().into_iter().filter_map(|id| self.panes.get(&id).map(|p| (id, p.generation))).collect()
    }

    pub(crate) fn cancel_session_input(&mut self, pane: PaneId) {
        use crate::close::CloseTarget;
        self.cancel_type_secret(pane);
        self.pane_profile_probe.take_if(|probe| probe.pane == pane);
        self.close_confirm.take_if(|c| matches!(c.target, CloseTarget::PaneProfile(id, _) | CloseTarget::Restart(id) if id == pane));
        if self.running_macro.as_ref().is_some_and(|r| r.pane == Some(pane) || r.targets.iter().any(|(id, _)| *id == pane)) {
            self.stop_macro(crate::i18n::t("Macro cancelled"));
        }
    }

    pub(crate) fn recipient(&self, pane: PaneId) -> Option<Recipient> {
        let p = self.panes.get(&pane)?;
        if p.exited.is_some() || p.disconnected { return None; }
        let mode = p.terminal.lock().mode();
        Some(Recipient {
            pane, generation: p.generation, input: p.profile.stream.as_ref().map_or_else(InputMode::default, |s| s.input_mode()),
            bracketed: self.config.terminal.bracketed_paste && mode.contains(TermMode::BRACKETED_PASTE),
            alternate: mode.contains(TermMode::ALT_SCREEN), read_only: p.read_only,
        })
    }

    pub(crate) fn recipients(&self, panes: &[PaneId]) -> Vec<Recipient> {
        panes.iter().filter_map(|&id| self.recipient(id)).collect()
    }

    fn paste_focus(&self) -> Option<Focus> {
        if !self.focused || self.quick_selection.is_some() || self.rewind.is_some() || self.overview.is_some()
            || self.menu.is_some() || self.close_confirm.is_some() || self.paste_confirm.is_some() { return None; }
        let pane = self.focused_pane().and_then(|id| self.panes.get(&id).map(|p| (id, p.generation)));
        let destination = if let Some(dialog) = &self.vault_prompt {
            Destination::Vault(self.vault_input_id, dialog.focus)
        } else if let Some(e) = &self.paste_editor {
            Destination::Editor(self.paste_request, e.focus)
        } else if let Some(f) = &self.ssh_forward_form {
            Destination::Forward(f.pane, f.focus)
        } else if let Some(o) = &self.overlay {
            match &o.parameters {
                Some(form) => Destination::Parameter(crate::ui_target::Target { id: form.active_index(), revision: o.opened_at }),
                None => Destination::Palette(o.kind, o.opened_at),
            }
        } else if let Some(dialog) = self.settings.as_ref().and_then(|p| p.vault_dialog.as_ref()) {
            Destination::Vault(self.vault_input_id, dialog.focus)
        } else if let Some(e) = self.settings.as_ref().and_then(|p| p.editor.as_ref()).filter(|e| e.password_focused()) {
            Destination::Vault(self.vault_input_id, e.focus)
        } else if self.config_editor_focused() {
            Destination::Config(self.config_editor.focus?)
        } else if self.sidebar_focused() && self.settings.is_none() && self.files.is_none() && self.rename.is_none() && self.pane_rename.is_none() {
            let snippets = self.snippet_focused();
            Destination::Sidebar(snippets, if snippets { self.snippet_panel.as_ref()?.focus } else { self.profile_sidebar.focus })
        } else if let Some((field, _)) = self.active_field() {
            Destination::Field(field, self.files.as_ref().and_then(|p| p.prompt.as_ref()).map(std::mem::discriminant))
        } else if self.settings.is_some() || self.files.is_some() || !self.terminal_has_focus() {
            return None;
        } else if self.ssh_auth_active() {
            let panel = self.ssh_auth.get(&pane?.0)?;
            Destination::Auth(panel.challenge.id, panel.focus)
        } else if let Some(id) = self.offered_pane() {
            Destination::Transfer(self.transfer(id))
        } else {
            pane?;
            Destination::Terminal(self.recipients(&self.paste_targets()))
        };
        Some(Focus { pane, tab: self.tabs.get(self.active).map(|t| t.key), destination })
    }

    pub(crate) fn check_paste_focus(&mut self) {
        if !self.clipboard_requests.pending.is_empty() && self.clipboard_requests.focus != self.paste_focus() {
            self.clipboard_requests.pending.clear();
            self.clipboard_requests.focus = None;
        }
    }

    pub(crate) fn request_paste(&mut self) {
        if let Some(target) = self.bind_paste(None) { self.push(Effect::RequestTargetedPaste(target)); }
    }

    pub fn bind_paste(&mut self, target: Option<PasteTarget>) -> Option<PasteTarget> {
        if matches!(target, Some(PasteTarget::Bound(_) | PasteTarget::ProgramClipboard { .. })) { return target; }
        let focus = self.paste_focus()?;
        if target.is_none() && matches!(focus.destination, Destination::Vault(..) | Destination::Auth(..) | Destination::Editor(..) | Destination::Config(_)) { return None; }
        let requests = &mut self.clipboard_requests;
        if requests.focus.as_ref() != Some(&focus) { requests.pending.clear(); }
        requests.focus = Some(focus);
        requests.next = requests.next.wrapping_add(1);
        if requests.pending.len() >= 256 { requests.pending.pop_front(); }
        requests.pending.push_back((requests.next, target));
        Some(PasteTarget::Bound(requests.next))
    }

    pub fn wants_clipboard_image(&self, target: PasteTarget) -> bool {
        matches!(target, PasteTarget::Bound(id) if self.clipboard_requests.pending.contains(&(id, None)))
            && self.image_paste_target().is_some()
    }

    fn take_paste(&mut self, id: u64) -> Option<Option<PasteTarget>> {
        self.check_paste_focus();
        let pending = &mut self.clipboard_requests.pending;
        let index = pending.iter().position(|(request, _)| *request == id)?;
        pending.remove(index).map(|(_, target)| target)
    }

    pub(crate) fn clipboard_text(&mut self, id: u64, text: String) {
        let target = self.take_paste(id);
        if text.is_empty() { return; }
        match target {
            Some(Some(target)) => self.on_event(target.event(text)),
            Some(None) => self.paste(text),
            None => {}
        }
    }

    pub fn clipboard_failed(&mut self, target: PasteTarget, error: &std::io::Error) {
        let PasteTarget::Bound(id) = target else { return };
        if self.take_paste(id).is_none() { return; }
        let message = if error.kind() == std::io::ErrorKind::ResourceBusy {
            crate::i18n::t("Another program is holding the clipboard; paste again").to_owned()
        } else {
            crate::i18n::tf("Cannot read the clipboard: {error}", &[("error", &error.to_string())])
        };
        self.toast(message, std::time::Duration::from_secs(4));
    }
    pub fn clipboard_image(&mut self, target: PasteTarget, result: std::io::Result<std::path::PathBuf>) {
        let PasteTarget::Bound(id) = target else { return };
        if self.take_paste(id) != Some(None) { return; }
        let Some((pane, generation)) = self.image_paste_target() else { return };
        match result {
            Ok(path) => self.image_paste_saved(pane, generation, path),
            Err(error) => self.image_paste_failed(&error.to_string()),
        }
    }
}

#[cfg(test)]
#[path = "../test/paste_target.rs"]
mod tests;
