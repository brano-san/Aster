use crate::app::{App, Effect};
use crate::files::Prompt;
use crate::input::{Key, Mods, MouseButton, PasteTarget};
use crate::overlay::OverlayKind;
use crate::panes::PaneId;
use crate::pointer::Owner;
use aster_gfx::render::Rect;
use std::cell::RefCell;
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Palette(OverlayKind),
    Search(PaneId),
    Tab(usize),
    Pane(PaneId),
    FileFilter(PaneId),
    FilePrompt(PaneId),
    SettingsQuery(usize),
    Setting(usize),
    Profile(usize, usize),
    Group(usize),
    Scheme(usize),
    Extension,
}

type OrderedStops = (f32, std::sync::Arc<Vec<(u32, f32)>>);

pub(crate) struct FieldLayout {
    pub ordered: Option<OrderedStops>,
    pub field: Field,
    pub bounds: Rect,
    pub text: std::sync::Arc<str>,
    pub stops: Vec<(usize, f32)>,
}

impl FieldLayout {
    pub(crate) fn offset(&self, x: f32) -> usize {
        if let Some((origin, stops)) = &self.ordered {
            let at = x - origin;
            let right = stops.partition_point(|p| p.1 < at).min(stops.len() - 1);
            let left = right.saturating_sub(1);
            let i = if (stops[left].1 - at).abs() <= (stops[right].1 - at).abs() { left } else { right };
            return stops[i].0 as usize;
        }
        self.stops.iter().min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs())).map_or(0, |p| p.0)
    }
}

struct Selection {
    field: Field,
    text: std::sync::Arc<str>,
    anchor: usize,
    cursor: usize,
}

impl Selection {
    fn range(&self) -> Range<usize> { self.anchor.min(self.cursor)..self.anchor.max(self.cursor) }
}

enum Destination { Terminal(PaneId, Vec<crate::paste_target::Recipient>), Field(Field) }

#[derive(Default)]
pub(crate) struct Primary {
    pub enabled: bool,
    pub layout: RefCell<Vec<FieldLayout>>,
    pub windows: RefCell<crate::input_layout::Cache>,
    selection: Option<Selection>,
    dragging: bool,
    serial: u64,
    pending: Option<Destination>,
}

impl Primary {
    pub fn editing(&self) -> bool { self.selection.is_some() }

    pub fn positions(&self, field: Field, text: &str) -> Option<(usize, usize)> {
        self.selection.as_ref().filter(|s| s.field == field && s.text.as_ref() == text).map(|s| (s.anchor, s.cursor))
    }

    pub fn cancel_request(&mut self) { self.pending = None; }

    pub fn reset_field(&mut self) {
        self.selection = None;
        self.dragging = false;
    }
}

impl App {
    pub fn set_primary_selection_enabled(&mut self, enabled: bool) { self.primary.enabled = enabled; }

    fn request_primary(&mut self, destination: Destination) {
        self.primary.serial = self.primary.serial.wrapping_add(1);
        self.primary.pending = Some(destination);
        self.push(Effect::RequestPrimaryPaste(PasteTarget::Primary(self.primary.serial)));
    }

    pub(crate) fn middle_paste(&mut self, pane: PaneId) {
        if self.primary.enabled { self.request_primary(Destination::Terminal(pane, self.recipients(&self.paste_targets()))); }
        else { self.request_paste(); }
    }

    pub(crate) fn finish_primary_paste(&mut self, request: u64, text: String) {
        if request != self.primary.serial { return; }
        let destination = self.primary.pending.take();
        if text.is_empty() { return; }
        match destination {
            Some(Destination::Terminal(pane, targets)) if !targets.is_empty() && targets == self.recipients(&self.paste_targets()) && self.focused_pane() == Some(pane) && self.terminal_has_focus()
                && !self.ssh_auth_active() && self.offered_pane().is_none() => {
                let text = self.normalize_paste(text);
                self.paste_terminal(text);
            }
            Some(Destination::Field(field)) if self.selection_valid(field) => {
                self.replace_field_selection(&text.replace(['\n', '\r'], " "));
            }
            _ => {}
        }
    }

    pub(crate) fn active_field(&self) -> Option<(Field, &str)> {
        let owner = self.pointer_owner();
        let dialog = matches!(owner, Owner::Settings | Owner::ProfileChoice | Owner::Choice);
        if owner == Owner::Overlay {
            return self.overlay.as_ref().filter(|o| o.accepts_input()).map(|o| (Field::Palette(o.kind), o.query.as_str()));
        }
        if owner.covers_panes() && !dialog { return None; }
        if let Some(e) = self.rename.as_ref().filter(|_| !dialog) { return Some((Field::Tab(e.tab), &e.text)); }
        if let Some(e) = self.pane_rename.as_ref().filter(|_| !dialog) { return Some((Field::Pane(e.pane), &e.text)); }
        if let Some(p) = self.files.as_ref().filter(|_| !dialog) {
            return match &p.prompt {
                Some(Prompt::GoTo(t) | Prompt::Upload(t) | Prompt::NewFolder(t) | Prompt::Chmod { text: t, .. } | Prompt::Rename { text: t, .. }) => Some((Field::FilePrompt(p.pane), t)),
                None if p.crumb.is_none() => Some((Field::FileFilter(p.pane), &p.query)),
                _ => None,
            };
        }
        if let Some(p) = &self.settings {
            if p.editing_passphrase() || p.capture.is_some() || p.choice_menu.is_some() || p.deleting_scheme.is_some() { return None; }
            if let Some(e) = &p.editor {
                let f = e.tabs.get(e.tab)?.fields.get(e.focus)?;
                return (e.choice.is_none() && f.editable && !f.is_password()).then_some((Field::Profile(e.tab, e.focus), &f.value));
            }
            if let Some(e) = &p.group_editor { return matches!(e.focus, 0 | 2 | 3).then(|| (Field::Group(e.focus), e.fields[e.focus].as_str())); }
            if let Some(e) = &p.scheme_editor { return e.fields.get(e.focus).map(|s| (Field::Scheme(e.focus), s.as_str())); }
            if let Some(edit) = &p.editing { return p.editing_current().then(|| (Field::Setting(p.shown[p.selected]), edit.text())); }
            if p.extensions_page() && (p.extensions.editing || !p.extensions.available) { return Some((Field::Extension, &p.extensions.input)); }
            return (!self.config_editor_focused()).then_some((Field::SettingsQuery(p.page), &p.query));
        }
        self.search.as_ref().filter(|_| !self.ssh_auth_active()).map(|b| (Field::Search(b.pane), b.query.as_str()))
    }

    fn selection_valid(&self, field: Field) -> bool {
        self.active_field().is_some_and(|(active, text)| active == field && self.primary.positions(field, text).is_some())
    }

    pub(crate) fn primary_field_down(&mut self, x: f32, y: f32, button: MouseButton, clicks: u8) -> bool {
        self.primary.cancel_request();
        if button != MouseButton::Left && !(self.primary.enabled && button == MouseButton::Middle) { return false; }
        let hit = self.primary.layout.borrow().iter().rev().find(|l| l.bounds.contains(x, y)).map(|l| (l.field, l.offset(x), l.text.clone()));
        let Some((field, at, text)) = hit else { self.primary.reset_field(); return false };
        if !self.primary.enabled && !matches!(field, Field::FilePrompt(_)) { return false; }
        if self.active_field() != Some((field, text.as_ref())) {
            self.primary.reset_field();
            if !self.focus_clicked_field(field, x, y) || self.active_field() != Some((field, text.as_ref())) { return false; }
        }
        if let Some(page) = &mut self.settings {
            match field {
                Field::Setting(_) => page.font_replace = false,
                Field::Scheme(_) => { if let Some(e) = &mut page.scheme_editor { e.replace = false; } }
                _ => {}
            }
        }
        let mut anchor = at;
        let mut cursor = at;
        if button == MouseButton::Left {
            if clicks >= 3 { anchor = 0; cursor = text.len(); }
            else if clicks == 2 {
                let word = |c: char| c.is_alphanumeric() || c == '_';
                anchor = text[..at].trim_end_matches(word).len();
                cursor += text[at..].chars().take_while(|c| word(*c)).map(char::len_utf8).sum::<usize>();
            } else if self.mouse_mods.shift {
                anchor = self.primary.positions(field, &text).map_or(text.len(), |p| p.0);
            }
        }
        self.primary.selection = Some(Selection { field, text, anchor, cursor });
        self.primary.dragging = button == MouseButton::Left;
        if button == MouseButton::Middle { self.request_primary(Destination::Field(field)); }
        self.dirty = true;
        true
    }

    fn focus_clicked_field(&mut self, field: Field, x: f32, y: f32) -> bool {
        if self.overlay.is_some() || self.menu.is_some() || self.paste_confirm.is_some() || self.close_confirm.is_some() { return false; }
        let Some(p) = self.settings.as_ref() else { return false };
        if p.editing_passphrase() || p.capture.is_some() || p.choice_menu.is_some() || p.deleting_scheme.is_some() { return false; }
        let Some(geo) = self.presented_settings() else { return false };
        if geo.suggestions.iter().any(|(_, rect)| rect.contains(x, y)) { return false; }
        match field {
            Field::Profile(tab, _) if p.editor.as_ref().is_some_and(|e| e.tab == tab && e.choice.is_none()) => self.profile_modal_click(geo.page, x, y),
            Field::Group(_) if p.group_editor.as_ref().is_some_and(|e| e.choice.is_none()) => self.profile_modal_click(geo.page, x, y),
            Field::Scheme(_) if p.scheme_editor.is_some() => self.scheme_editor_click(geo.page, x, y),
            _ if p.editor.is_some() || p.group_editor.is_some() || p.scheme_editor.is_some() => false,
            Field::SettingsQuery(page) if p.page == page && geo.field.contains(x, y) => {
                self.settings_click(x, y);
                true
            }
            Field::Setting(id) if geo.list.contains(x, y) && geo.rows.iter().any(|row| matches!(row.kind, crate::settings::RowKind::Item(i) if p.shown.get(i) == Some(&id)) && row.control.contains(x, y)) => {
                self.settings_click(x, y);
                true
            }
            Field::Extension if p.extensions_page() => self.extensions_click(geo.list, x, y),
            _ => false,
        }
    }

    pub(crate) fn primary_field_move(&mut self, x: f32) -> bool {
        if !self.primary.dragging { return false; }
        if let Some(s) = &mut self.primary.selection {
            if let Some(l) = self.primary.layout.borrow().iter().find(|l| l.field == s.field && (std::sync::Arc::ptr_eq(&l.text, &s.text) || l.text == s.text)) {
                s.cursor = l.offset(x);
            }
        }
        self.dirty = true;
        true
    }

    fn publish_field(&mut self) {
        if !self.primary.enabled { return; }
        if let Some(s) = &self.primary.selection {
            if self.selection_valid(s.field) && !s.range().is_empty() {
                self.push(Effect::SetPrimarySelection(self.redact_output(s.text[s.range()].to_owned())));
            }
        }
    }

    pub(crate) fn primary_field_up(&mut self) -> bool {
        if !std::mem::take(&mut self.primary.dragging) { return false; }
        self.publish_field();
        true
    }

    pub(crate) fn primary_field_key(&mut self, key: Key, mods: Mods) -> bool {
        if mods.alt || mods.meta { return false; }
        let Some((field, text)) = self.active_field() else { return false };
        let prompt = matches!(field, Field::FilePrompt(_));
        if !self.primary.enabled && !prompt { return false; }
        let positions = self.primary.positions(field, text);
        let (mut anchor, mut cursor) = positions.unwrap_or((text.len(), text.len()));
        match key {
            Key::Char('A') if mods.ctrl => { anchor = 0; cursor = text.len(); }
            Key::Left | Key::Right | Key::Home | Key::End if mods.shift || (prompt || positions.is_some()) && !mods.ctrl => {
                cursor = match key {
                    Key::Home => 0,
                    Key::End => text.len(),
                    Key::Left if !mods.shift && anchor != cursor => cursor.min(anchor),
                    Key::Right if !mods.shift && anchor != cursor => cursor.max(anchor),
                    Key::Left => text[..cursor].char_indices().next_back().map_or(0, |p| p.0),
                    _ => cursor + text[cursor..].chars().next().map_or(0, char::len_utf8),
                };
                if !mods.shift { anchor = cursor; }
            }
            Key::Char('C' | 'X') if mods.ctrl && anchor != cursor => {
                let selected = text[anchor.min(cursor)..anchor.max(cursor)].to_owned();
                self.push(Effect::SetClipboard(self.redact_output(selected)));
                self.swallow_control = true;
                if key == Key::Char('X') { self.replace_field_selection(""); }
                return true;
            }
            Key::Backspace | Key::Delete if positions.is_some() && !mods.ctrl => {
                if anchor == cursor {
                    if key == Key::Backspace { anchor = text[..cursor].char_indices().next_back().map_or(0, |p| p.0); }
                    else { anchor += text[cursor..].chars().next().map_or(0, char::len_utf8); }
                }
                self.primary.selection.as_mut().unwrap().anchor = anchor;
                self.swallow_control = true;
                return self.replace_field_selection("");
            }
            _ => return false,
        }
        self.primary.selection = Some(Selection { field, text: text.into(), anchor, cursor });
        if mods.ctrl { self.swallow_control = true; }
        self.publish_field();
        self.dirty = true;
        true
    }

    pub(crate) fn replace_field_selection(&mut self, inserted: &str) -> bool {
        let Some(mut s) = self.primary.selection.take() else { return false };
        if self.active_field() != Some((s.field, s.text.as_ref())) { return false; }
        let range = s.range();
        let clean: String = inserted.chars().filter(|c| !c.is_control()).collect();
        let mut value = s.text.to_string();
        value.replace_range(range.clone(), &clean);
        let mut at = range.start + clean.len();
        match s.field {
            Field::Palette(_) => {
                let overlay = self.overlay.as_mut().unwrap();
                at = overlay.insert_at(range, &clean);
                self.session_search_edited();
                self.preview_scheme();
            }
            Field::Search(_) => { self.search.as_mut().unwrap().query = value; self.rerun_search(); }
            Field::Tab(_) => self.rename.as_mut().unwrap().text = value,
            Field::Pane(_) => self.pane_rename.as_mut().unwrap().text = value,
            Field::FileFilter(_) => {
                let p = self.files.as_mut().unwrap();
                p.query = value;
                p.refilter();
                self.list_motion.files = Default::default();
            }
            Field::FilePrompt(_) => {
                if let Some(Prompt::GoTo(t) | Prompt::Upload(t) | Prompt::NewFolder(t) | Prompt::Chmod { text: t, .. } | Prompt::Rename { text: t, .. }) = &mut self.files.as_mut().unwrap().prompt { *t = value; }
            }
            Field::SettingsQuery(_) => {
                let p = self.settings.as_mut().unwrap();
                p.query = value;
                if p.extensions_page() { p.extensions.scroll = 0.0; p.extensions.focus = None; }
                else { p.refilter(); self.list_motion.settings = Default::default(); }
            }
            Field::Setting(_) => {
                let p = self.settings.as_mut().unwrap();
                if let Some(edit) = &mut p.editing { *edit.text_mut() = value; }
                p.font_replace = false;
                self.filter_fonts();
            }
            Field::Profile(tab, i) => {
                let e = self.settings.as_mut().unwrap().editor.as_mut().unwrap();
                e.tabs[tab].fields[i].value = value;
                e.error = None;
            }
            Field::Group(i) => {
                let e = self.settings.as_mut().unwrap().group_editor.as_mut().unwrap();
                e.fields[i] = value;
                e.error.clear();
            }
            Field::Scheme(i) => {
                let e = self.settings.as_mut().unwrap().scheme_editor.as_mut().unwrap();
                e.fields[i] = value;
                e.replace = false;
                e.error = None;
            }
            Field::Extension => {
                let e = &mut self.settings.as_mut().unwrap().extensions;
                e.input = value;
                e.replace = false;
                e.editing = true;
            }
        }
        if let Some((field, text)) = self.active_field().filter(|(field, text)| *field == s.field && text.is_char_boundary(at)) {
            s = Selection { field, text: text.into(), anchor: at, cursor: at };
            self.primary.selection = Some(s);
        }
        self.dirty = true;
        true
    }
}
