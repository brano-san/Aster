use crate::app::{App, Drag};
use crate::input::{CursorIcon, Event, HitArea, Key, Mods, MouseButton};
use crate::keymap::{Action, Chord, Outcome};
use crate::overlay::OverlayKind;
use crate::view;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Owner {
    #[default]
    Base,
    Switcher,
    Menu,
    Vault,
    Close,
    PasteEditor,
    Paste,
    Overview,
    Forward,
    Overlay,
    Quick,
    Transfers,
    Settings,
    ProfileChoice,
    Choice,
    Rewind,
    Authentication,
}

impl Owner {
    pub(crate) fn covers_panes(self) -> bool {
        !matches!(self, Self::Base | Self::Authentication)
    }

    pub(crate) fn blocks_shortcuts(self) -> bool {
        self.covers_panes() && !matches!(self, Self::Transfers | Self::Settings | Self::ProfileChoice | Self::Choice)
    }

    pub(crate) fn has_text(self) -> bool {
        !self.covers_panes() || matches!(self, Self::Vault | Self::PasteEditor | Self::Forward | Self::Overlay | Self::Settings | Self::ProfileChoice | Self::Choice)
    }
}

impl App {
    pub(crate) fn top_layer(&self) -> Owner {
        if self.mru.selection().is_some() && !self.startup_locked() { Owner::Switcher } else { self.pointer_owner() }
    }

    fn startup_locked(&self) -> bool {
        self.vault_prompt.as_ref().is_some_and(|dialog| dialog.kind == crate::vault_settings::DialogKind::Startup)
    }

    pub(crate) fn pointer_owner(&self) -> Owner {
        if self.startup_locked() { return Owner::Vault; }
        if self.menu.is_some() { return Owner::Menu; }
        if self.vault_prompt.is_some() { return Owner::Vault; }
        if self.close_confirm.is_some() { return Owner::Close; }
        if self.paste_editor.is_some() { return Owner::PasteEditor; }
        if self.paste_confirm.is_some() { return Owner::Paste; }
        if self.overview.is_some() { return Owner::Overview; }
        if self.ssh_forward_form.is_some() { return Owner::Forward; }
        if self.overlay.is_some() { return Owner::Overlay; }
        if self.quick_selection.is_some() { return Owner::Quick; }
        if self.global_transfers_open() { return Owner::Transfers; }
        if let Some(page) = &self.settings {
            if page.profile_choice().is_some() { return Owner::ProfileChoice; }
            if page.editor.is_some() || page.group_editor.is_some() || page.scheme_editor.is_some() || page.vault_dialog.is_some() {
                return Owner::Settings;
            }
            if page.choice_menu.is_some() || !page.font_matches.is_empty() { return Owner::Choice; }
        }
        if self.rewind.is_some() { return Owner::Rewind; }
        if self.files.is_none() && self.settings.is_none() && self.ssh_auth_active() { return Owner::Authentication; }
        Owner::Base
    }

    pub(crate) fn layer_mouse(&self, owner: Owner) -> (f32, f32) {
        if self.pointer_layer == owner { self.mouse } else { (-1.0, -1.0) }
    }

    pub(crate) fn sync_pointer_layer(&mut self) {
        let owner = self.pointer_owner();
        self.sync_prompt_guard(owner);
        if self.pointer_layer == owner { return; }
        self.pointer_layer = owner;
        self.undo_pressed = false;
        self.hover = HitArea::Client;
        self.hover_link = None;
        self.hover_state = Default::default();
        self.drag = Drag::None;
        self.config_editor.dragging = false;
        if let Some(editor) = &mut self.paste_editor { editor.dragging = false; }
        self.primary.reset_field();
        self.set_cursor(CursorIcon::Default);
        self.dirty = true;
    }

    pub(crate) fn route_pointer(&mut self, event: &Event) -> bool {
        if !matches!(event, Event::MouseDown { .. } | Event::MouseUp { .. } | Event::MouseMove { .. } | Event::MouseLeave
            | Event::Wheel { .. } | Event::PreciseWheel { .. } | Event::FileDragOver { .. } | Event::FilesDropped { .. } | Event::DroppedFiles(_)) {
            return false;
        }
        self.sync_pointer_layer();
        let owner = self.pointer_layer;
        if owner == Owner::Base { return false; }
        match *event {
            Event::MouseLeave => {
                self.mouse = (-1.0, -1.0);
                if owner == Owner::Menu { self.menu_hover(-1.0, -1.0); }
                self.dirty = true;
                return true;
            }
            Event::MouseMove { x, y } | Event::MouseDown { x, y, .. } => {
                self.dirty |= owner != Owner::Overview && self.mouse != (x, y);
                self.mouse = (x, y);
            }
            Event::FileDragOver { .. } | Event::FilesDropped { .. } | Event::DroppedFiles(_) => {
                self.file_drag_leave();
                return true;
            }
            _ => {}
        }
        match owner {
            Owner::Authentication => {
                let Some(id) = self.focused_pane() else { return true };
                let Some(&(_, rect)) = self.layout.panes.iter().find(|(pane, _)| *pane == id) else { return true };
                let bounds = self.pane_terminal_rect(id, rect);
                match *event {
                    Event::MouseDown { x, y, button, .. } => { self.ssh_auth_click(id, bounds, x, y, button); }
                    Event::MouseMove { x, y } => {
                        let icon = if bounds.contains(x, y) { self.ssh_pointer_at(id, rect, x, y) } else { None };
                        self.set_cursor(icon.unwrap_or(CursorIcon::Default));
                    }
                    Event::Wheel { dy, .. } | Event::PreciseWheel { dy, .. } if dy.is_finite() => { self.ssh_auth_wheel(id, bounds, dy); }
                    _ => {}
                }
            }
            Owner::Vault => { self.vault_prompt_event(event); }
            Owner::Rewind => { self.rewind_event(event); }
            Owner::Overview => { self.overview_event(event); }
            Owner::PasteEditor => { self.paste_editor_event(event); }
            Owner::Forward => { self.ssh_forward_form_event(event); }
            _ => match *event {
                Event::MouseMove { x, y } => {
                    if owner == Owner::Menu { self.menu_hover(x, y); } else { self.primary_field_move(x); }
                }
                Event::MouseDown { x, y, button, clicks } => {
                    self.dirty = true;
                    if matches!(owner, Owner::Overlay | Owner::Settings) && self.primary_field_down(x, y, button, clicks) { return true; }
                    match owner {
                        Owner::Overlay => self.overlay_down(x, y, button),
                        Owner::Menu => self.menu_click(x, y),
                        Owner::Close if button == MouseButton::Left => self.close_click(x, y),
                        Owner::Paste if button == MouseButton::Left => self.paste_click(x, y),
                        Owner::Quick => self.cancel_quick_selection(),
                        Owner::Transfers if button == MouseButton::Left => self.global_transfers_click(x, y),
                        Owner::Settings | Owner::ProfileChoice if button == MouseButton::Left => self.settings_click(x, y),
                        Owner::Choice => {
                            if button == MouseButton::Left && self.presented_settings().is_some_and(|g| g.suggestions.iter().any(|(_, r)| r.contains(x, y))) {
                                self.settings_click(x, y);
                            } else {
                                self.commit_edit();
                            }
                        }
                        _ => {}
                    }
                }
                Event::MouseUp { button: MouseButton::Left, .. } => { self.primary_field_up(); }
                Event::Wheel { dy, .. } => self.layer_wheel(owner, dy, None),
                Event::PreciseWheel { dy, pixels_per_notch, .. } if pixels_per_notch.is_finite() && pixels_per_notch > 0.0 => {
                    self.layer_wheel(owner, dy / pixels_per_notch, Some(dy));
                }
                _ => {}
            }
        }
        true
    }

    pub(crate) fn layer_key(&mut self, owner: Owner, key: Key, mods: Mods) -> bool {
        let event = Event::Key { key, mods, pressed: true };
        match owner {
            Owner::Base | Owner::Authentication | Owner::Switcher => return false,
            Owner::Menu | Owner::Close | Owner::Paste => {
                self.swallow_char = key == Key::Space;
                match owner {
                    Owner::Menu => self.menu_key(key),
                    Owner::Close => self.close_key(key),
                    _ => self.paste_key(key),
                }
            }
            Owner::Vault => { self.vault_prompt_event(&event); }
            Owner::PasteEditor => { self.paste_editor_event(&event); }
            Owner::Overview => { self.overview_event(&event); }
            Owner::Rewind => { self.rewind_event(&event); }
            Owner::Forward => {
                self.ssh_forward_form_event(&event);
                self.swallow_char = key == Key::Space && self.ssh_forward_form.is_none();
            }
            Owner::Quick => {
                self.swallow_control = true;
                if key == Key::Escape { self.cancel_quick_selection(); }
            }
            Owner::Overlay => if !self.primary_field_key(key, mods) { self.overlay_key(key, mods); },
            Owner::Transfers => match self.keymap.press(Chord { key, mods }) {
                Outcome::Action(Action::SftpTransfers) => self.toggle_global_transfers(),
                Outcome::Action(action @ (Action::Tab(_) | Action::NextTab | Action::PreviousTab | Action::NextMruTab | Action::PreviousMruTab | Action::ToggleLastTab | Action::NewTab)) => self.run(action),
                _ => self.global_transfers_key(key),
            },
            Owner::Settings | Owner::ProfileChoice | Owner::Choice => if !self.primary_field_key(key, mods) { self.settings_page_key(key, mods); },
        }
        true
    }

    pub(crate) fn layer_char(&mut self, owner: Owner, c: char, alt: bool) -> bool {
        let editing = matches!(owner, Owner::Overlay | Owner::Settings | Owner::ProfileChoice | Owner::Choice);
        if editing && self.primary.editing() && !c.is_control() && self.replace_field_selection(&c.to_string()) { return true; }
        match owner {
            Owner::Base | Owner::Authentication => return false,
            Owner::Switcher | Owner::Menu | Owner::Close | Owner::Paste | Owner::Overview | Owner::Rewind | Owner::Transfers => {}
            Owner::Vault => { self.vault_prompt_event(&Event::Char(c)); }
            Owner::PasteEditor => { self.paste_editor_event(&Event::Char(c)); }
            Owner::Forward => { self.ssh_forward_form_event(&Event::Char(c)); }
            Owner::Quick => if !alt && c.is_ascii_alphabetic() { self.quick_selection_char(c); },
            Owner::Overlay => {
                if let Some(overlay) = self.overlay.as_mut().filter(|_| !c.is_control()) {
                    overlay.insert(&c.to_string());
                    self.dirty = true;
                }
                self.session_search_edited();
                self.preview_scheme();
            }
            Owner::Settings | Owner::ProfileChoice | Owner::Choice => self.settings_text(&c.to_string()),
        }
        true
    }

    pub(crate) fn layer_paste(&mut self, owner: Owner, text: &str) -> bool {
        match owner {
            Owner::PasteEditor => { self.paste_editor_event(&Event::Pasted(text.to_owned())); }
            Owner::Forward => { self.ssh_forward_form_text(text); }
            Owner::Menu | Owner::Close | Owner::Paste => self.toast(crate::i18n::t("Close the open dialog and paste again").to_owned(), crate::app::TOAST),
            Owner::Vault | Owner::Overview | Owner::Quick | Owner::Transfers | Owner::Rewind => {}
            _ => return false,
        }
        true
    }

    fn layer_wheel(&mut self, owner: Owner, dy: f32, pixels: Option<f32>) {
        if !dy.is_finite() || dy == 0.0 { return; }
        match owner {
            Owner::Menu => self.close_menu(),
            Owner::Transfers => self.global_transfers_wheel(dy),
            Owner::Settings | Owner::ProfileChoice => self.settings_wheel(dy, pixels),
            Owner::Choice if self.settings.as_ref().is_some_and(|p| p.choice_menu.is_some()) => self.settings_wheel(dy, pixels),
            Owner::Overlay if !self.scroll_overlay_wheel(dy, pixels) => {
                if let Some(o) = self.overlay.as_mut() {
                    o.step(if dy > 0.0 { -1 } else { 1 });
                    self.dirty = true;
                }
            }
            _ => {}
        }
    }

    fn overlay_down(&mut self, x: f32, y: f32, button: MouseButton) {
        let Some(o) = self.overlay.as_ref() else { return };
        if button != MouseButton::Left { return; }
        if matches!(o.kind, OverlayKind::CommandOutput(..)) {
            let input = view::overlay_geometry(self, o).input;
            if let Some(i) = view::output_filter_buttons(input, self.ui()).iter().position(|rect| rect.contains(x, y)) {
                return self.toggle_output_filter(i == 0);
            }
        }
        match view::overlay_hit(self, o, x, y) {
            Some(Some(i)) => {
                let o = self.overlay.as_mut().unwrap();
                o.selected = i;
                if let Some(v) = o.selected_value() {
                    let kind = o.kind;
                    let action = o.selected_pick().map(|p| p.action.clone()).unwrap_or_default();
                    self.choose_row(kind, v, action);
                }
            }
            Some(None) => {}
            None => self.close_overlay(),
        }
    }
}

#[cfg(test)]
#[path = "../test/pointer.rs"]
mod tests;
