use crate::input::{Key, Mods};
use crate::keymap::{Action, Chord, Outcome};
use crate::keys::{encode_alt_char, encode_key};
use crate::pointer::Owner;
use aster_vt::TermMode;
use super::{PaneTransfer, App};

impl App {
    pub(super) fn on_key(&mut self, key: Key, mods: Mods) {
        if key == Key::Escape && self.protocol_focus() && self.running_macro.as_ref().is_some_and(|run| run.pane == self.focused_pane()) {
            self.swallow_control = true;
            return self.stop_macro(crate::i18n::t("Macro cancelled"));
        }
        if self.key_table.is_some() && self.protocol_focus() && self.table_key(key, mods) {
            self.protocol_chars = self.key_details.text.chars().count().max(1);
            return;
        }
        if self.copy_mode_key(key, mods) {
            return;
        }
        let ssh_auth = self.ssh_auth_active();
        let owner = self.top_layer();
        let modal = owner.covers_panes() || self.rename.is_some() || self.pane_rename.is_some() || self.settings.is_some() || self.files.is_some() || self.sidebar_focused() || self.notice_focused() || self.rearranging() || ssh_auth;
        self.swallow_char = false;
        self.swallow_chord = None;
        self.swallow_control = (modal || self.tabs.is_empty()) && matches!(key, Key::Enter | Key::Escape | Key::Tab | Key::Backspace);
        if !modal && !mods.any() && self.protocol_focus() && matches!(key, Key::Enter | Key::Escape) && self.focused_pane().is_some_and(|id| self.correction_key(id, key)) {
            self.swallow_control = true;
            return;
        }
        if crate::chord_hint::cancels(key, self.keymap.is_pending()) {
            self.reset_shortcut();
            self.swallow_chord = Some(key);
            return;
        }
        if owner == Owner::Switcher {
            if key == Key::Escape {
                self.mru.cancel();
                self.swallow_char = true;
                self.dirty = true;
            } else if key != Key::Other {
                if let Outcome::Action(action @ (Action::NextMruTab | Action::PreviousMruTab)) = self.keymap.press(Chord { key, mods }) {
                    self.switch_mru(action, mods.ctrl);
                }
                self.swallow_chord = Some(key);
            }
            return;
        }
        if self.prompt_ignores_key(owner, key) || self.layer_key(owner, key, mods) || self.config_notice_key(key, mods) || self.update_key(key, mods) { return; }
        if !modal && key == Key::Escape && self.focused_pane().and_then(|id| self.panes.get_mut(&id)).and_then(|p| p.paste_progress.pop_front()).is_some() {
            self.swallow_control = true;
            self.dirty = true;
            return;
        }
        if !modal && self.search.is_none() && self.cancel_focused_reconnect() {
            self.swallow_char = true;
            self.reset_shortcut();
            return;
        }
        if self.primary_field_key(key, mods) { return; }
        if self.rename.is_some() {
            return self.rename_key(key, mods);
        }
        if self.pane_rename.is_some() {
            return self.pane_rename_key(key, mods);
        }
        if crate::menu::is_menu_key(key, mods) && self.open_menu_for_focus() { return; }
        if self.files.is_some() {
            match self.keymap.press(Chord { key, mods }) {
                Outcome::Action(Action::OpenFiles) => return self.close_files(),
                Outcome::Action(Action::SftpTransfers) => return self.toggle_global_transfers(),
                _ => {}
            }
            return self.files_key(key, mods);
        }
        if !modal {
            if let Some(pane) = self.offered_pane() {
                self.swallow_control = true;
                return self.offer_key(pane, key, mods);
            }
        }
        if self.settings.is_some() { return self.settings_page_key(key, mods); }
        if !modal && mods.ctrl && mods.alt && !mods.shift && !mods.meta && matches!(key, Key::Up | Key::Down)
            && self.stack_arrow(key, mods) { return; }
        if self.protocol_focus() && self.hook_preview_key(key, mods) { return; }
        if self.protocol_focus() && self.git_view_key(key, mods) { return; }
        if self.protocol_focus() && self.viewer_key(key, mods) { return; }
        if self.sidebar_key(key, mods) {
            return;
        }
        if self.rearrange_key(key, mods) {
            self.swallow_chord = Some(key);
            return;
        }
        if ssh_auth {
            if mods.ctrl && !matches!(key, Key::Char('C' | 'V')) {
                if let Outcome::Action(action) = self.keymap.press(Chord { key, mods }) {
                    if action.works_beside_settings() {
                        self.swallow_chord = Some(key);
                        return self.run_shortcut(action, mods);
                    }
                }
            }
            return self.ssh_auth_key(key, mods);
        }
        if key == Key::Other && ((self.key_details.functional.is_none() && self.key_details.unmodified.is_none()) || !self.mode().intersects(TermMode::KITTY_KEYBOARD_PROTOCOL)) {
            return;
        }
        if !self.keymap.is_pending() && self.search_key(key, mods) {
            return;
        }
        if self.search.is_none() && !self.keymap.is_pending() && !mods.ctrl && !mods.alt && !mods.meta && (!mods.shift || key == Key::Char('S')) && self.task_key(key) {
            self.swallow_control = true;
            self.swallow_chord = Some(key);
            return;
        }
        let outcome = self.press_chord(Chord { key, mods });
        if outcome != Outcome::Action(Action::FillPassword) && key != Key::Other {
            self.dismiss_offer();
        }
        match outcome {
            Outcome::Action(a) => {
                self.swallow_chord = Some(key);
                self.run_shortcut(a, mods);
            }
            Outcome::Pending => self.swallow_chord = Some(key),
            Outcome::None if self.search.is_some() => { self.search_key(key, mods); }
            Outcome::None if self.sidebar_focused() => {}
            Outcome::None if self.rearranging() => {}
            Outcome::None if self.tabs.is_empty() => {
                if mods == Mods::NONE {
                    self.start_key(key);
                }
            }
            Outcome::None => {
                let mode = self.mode();
                if self.protocol_press(key, mods, mode) { return; }
                if let Some(e) = encode_key(key, mods, mode) {
                    self.swallow_char = e.swallows_char;
                    self.write_focused(e.bytes);
                } else if key == Key::Apps && mods == Mods::NONE && self.terminal_has_focus() {
                    self.open_cursor_menu();
                }
            }
        }
    }

    pub(crate) fn settings_page_key(&mut self, key: Key, mods: Mods) {
        let Some(page) = self.settings.as_ref() else { return };
        if page.capture.is_some() {
            self.swallow_char = true;
            return self.settings_key(key, mods);
        }
        if page.editing_passphrase() || page.editor.is_some() || page.group_editor.is_some() || page.scheme_editor.is_some() || page.deleting_scheme.is_some() {
            return self.settings_key(key, mods);
        }
        let editing = page.editing() || page.extensions.editing || self.config_editor_focused();
        if !editing && page.current_shortcut().is_some() && crate::settings::shortcut_edit_key(key, mods) {
            self.reset_shortcut();
            return self.settings_key(key, mods);
        }
        match self.keymap.press(Chord { key, mods }) {
            Outcome::Action(Action::Settings) => return self.close_settings(),
            Outcome::Action(a) if !editing && a.works_beside_settings() => {
                self.swallow_chord = Some(key);
                return self.run_shortcut(a, mods);
            }
            _ => {}
        }
        self.settings_key(key, mods);
    }

    pub(crate) fn run_shortcut(&mut self, action: Action, mods: Mods) {
        if mods.ctrl && matches!(action, Action::NextMruTab | Action::PreviousMruTab) {
            self.switch_mru(action, true);
        } else {
            self.run(action);
        }
    }

    pub(super) fn protocol_focus(&self) -> bool {
        self.terminal_has_focus() && self.search.is_none() && self.copy_mode.is_none_or(|mode| Some(mode.pane) != self.focused_pane())
            && self.offered_pane().is_none() && !self.ssh_auth_active() && self.mru.selection().is_none()
    }

    pub(super) fn protocol_press(&mut self, key: Key, mods: Mods, mode: TermMode) -> bool {
        let encoded = crate::keyboard_protocol::encode(key, mods, mode, &self.key_details, false);
        let text_key = matches!(key, Key::Char(_) | Key::Other | Key::Space) && !self.key_details.text.is_empty();
        if encoded.is_none() && !text_key { return false; }
        if let Some(pane) = self.focused_pane().filter(|_| mode.contains(TermMode::REPORT_EVENT_TYPES)) {
            self.reported_keys.insert((key, self.key_details.functional), pane);
        }
        let Some(encoded) = encoded else { return false };
        self.protocol_chars = if encoded.swallows_char { self.key_details.text.chars().count().max(1) } else { 0 };
        self.swallow_char = false;
        self.write_focused(encoded.bytes);
        true
    }

    pub(super) fn protocol_release(&mut self, key: Key, mods: Mods) {
        let Some(pane) = self.reported_keys.remove(&(key, self.key_details.functional)) else { return };
        if self.focused_pane() != Some(pane) || !self.protocol_focus() { return; }
        if let Some(encoded) = crate::keyboard_protocol::encode(key, mods, self.mode(), &self.key_details, true) {
            self.write_focused(encoded.bytes);
        }
    }

    pub(super) fn on_char(&mut self, c: char, alt: bool) {
        if self.key_table.is_some() && self.protocol_focus() {
            self.expire_table(self.clock());
            if self.key_table.is_some() { return; }
        }
        if self.protocol_chars > 0 {
            self.protocol_chars -= 1;
            return;
        }
        let owner = self.top_layer();
        if owner == Owner::Switcher {
            return;
        }
        if std::mem::take(&mut self.swallow_char) {
            return;
        }
        if let Some(key) = self.swallow_chord.take() {
            if c.is_control() || matches!(key, Key::Char(k) if k.eq_ignore_ascii_case(&c)) {
                return;
            }
        }
        if std::mem::take(&mut self.swallow_control) && c.is_control() {
            return;
        }
        if self.prompt_ignores_text(owner) || self.layer_char(owner, c, alt) || self.notice_focused() { return; }
        if !alt && self.copy_mode_char(c) {
            return;
        }
        if self.primary.editing() && !c.is_control() && self.replace_field_selection(&c.to_string()) { return; }
        if self.rename.is_some() {
            return self.rename_text(&c.to_string());
        }
        if self.pane_rename.is_some() {
            return self.pane_rename_text(&c.to_string());
        }
        if self.files.is_some() {
            return self.files_text(&c.to_string());
        }
        if self.settings.is_some() {
            return self.settings_text(&c.to_string());
        }
        if self.sidebar_focused() {
            return self.sidebar_text(&c.to_string());
        }
        if self.rearranging() {
            return self.rearrange_char(c);
        }
        if self.ssh_auth_active() && self.ssh_auth_text(&c.to_string()) { return; }
        if let Some(pane) = self.offered_pane() {
            if !c.is_control() {
                if let Some((PaneTransfer::AwaitingFiles | PaneTransfer::DebugPath { .. }, p)) = self.offers.get_mut(&pane) {
                    p.push(c);
                }
                self.dirty = true;
            }
            return;
        }
        if self.search.is_some() {
            if !alt {
                self.search_char(c);
            }
            return;
        }
        if self.cancel_focused_reconnect() {
            return;
        }
        if self.focused_pane().and_then(|id| self.panes.get(&id)).is_some_and(|p| p.task_paused) { return; }
        let bytes = if alt && self.config.terminal.alt_is_meta {
            encode_alt_char(c)
        } else {
            let mut buf = [0u8; 4];
            c.encode_utf8(&mut buf).as_bytes().to_vec()
        };
        self.write_focused(bytes);
    }
}

#[cfg(test)]
#[path = "../../test/keyboard.rs"]
mod tests;
