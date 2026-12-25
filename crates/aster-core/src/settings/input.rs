use crate::vault_settings::{AfterUnlock, DialogKind};
use crate::app::{App, Drag, Effect};
use crate::i18n::{t, tf};
use crate::input::{Key, Mods};
use crate::keymap::{format_binding, Action, Chord};
use std::collections::BTreeSet;
use crate::shortcut_capture::{Capture, Target, Outcome as CaptureOutcome};
use toml::Value;
use super::catalog::{Control, Setting, SETTINGS, PROFILES, PAGES};
use super::values::{get, color_value, is_font_weight, number_text};
use super::geometry::{RowKind, Scrollbar, SettingsGeometry};
use crate::setting_edit::InlineEdit;
use super::{VaultRow, SettingsPage, NumberOptions, ChoiceMenu};

pub(crate) fn shortcut_edit_key(key: Key, mods: Mods) -> bool {
    matches!(key, Key::Enter | Key::Insert) && mods == Mods::NONE || key == Key::Delete && !mods.ctrl && !mods.meta && !mods.alt
}

impl App {
    pub(super) fn set_shortcuts(&mut self, action: Action, bindings: Option<Vec<String>>) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        let mut config = self.config.clone();
        let reset = bindings.is_none();
        match bindings {
            Some(b) => {
                config.hotkeys.insert(action.id(), b);
            }
            None => {
                config.hotkeys.remove(&action.id());
            }
        }
        if config != self.config {
            self.set_config(config);
            if reset && self.config.defined_below(&["hotkeys".to_owned(), action.id()]) {
                let defaults = self.keymap.bindings_of(&action).map(format_binding).collect();
                let mut config = self.config.clone();
                config.hotkeys.insert(action.id(), defaults);
                self.set_config(config);
            }
            self.push_save_config();
        }
    }

    fn finish_shortcut_capture(&mut self) {
        let Some(Capture { action, target, chords, .. }) = self.settings.as_mut().and_then(|p| p.capture.take()) else { return };
        self.dirty = true;
        if self.config.read_only() {
            if let Some(page) = self.settings.as_mut() { page.capture = None; }
            return self.warn_read_only_config();
        }
        let current: Vec<_> = self.keymap.bindings_of(&action).cloned().collect();
        let Some(bindings) = target.updated(&current, &chords) else {
            self.settings.as_mut().unwrap().notice = Some(t("Shortcut changed. Select again.").into());
            return;
        };
        let Some(text) = crate::shortcut_capture::capture_text(&chords) else {
            self.settings.as_mut().unwrap().notice = Some(t("This shortcut cannot be saved. Choose another.").into());
            return;
        };
        let mut taken = Vec::new();
        let mut config = self.config.clone();
        for other in self.keymap.actions_for_binding(&chords).filter(|o| **o != action).collect::<BTreeSet<_>>() {
            let current: Vec<String> = self.keymap.bindings_of(other).map(format_binding).collect();
            if current.contains(&text) {
                config.hotkeys.insert(other.id(), current.into_iter().filter(|b| *b != text).collect());
                taken.push(other.label());
            }
        }
        if bindings != current { config.hotkeys.insert(action.id(), bindings.iter().map(format_binding).collect()); }
        if config != self.config {
            self.set_config(config);
            self.push_save_config();
        }
        let mut notes = Vec::new();
        if !taken.is_empty() { notes.push(tf("{shortcut} was taken from {actions}", &[("shortcut", &text), ("actions", &taken.join(", "))])); }
        for (binding, owner) in self.keymap.overlapping(&chords) {
            let (sequence, blocked, first, first_owner) = if binding.len() < chords.len() { (&chords, &action, binding, owner) } else { (binding, owner, &chords, &action) };
            notes.push(tf("{sequence} ({blocked}) will not work because {shortcut} already runs {action}", &[
                ("sequence", &format_binding(sequence)), ("blocked", &blocked.label()), ("shortcut", &format_binding(first)), ("action", &first_owner.label())]));
        }
        if let Some(page) = self.settings.as_mut() {
            page.capture = None;
            page.notice = (!notes.is_empty()).then(|| notes.join(". "));
        }
    }

    pub(super) fn capture_key(&mut self, key: Key, mods: Mods) {
        let now = self.clock();
        let Some(capture) = self.settings.as_mut().and_then(|p| p.capture.as_mut()) else { return };
        match capture.press(Chord { key, mods }, now) {
            CaptureOutcome::Save => self.finish_shortcut_capture(),
            CaptureOutcome::Cancel => self.settings.as_mut().unwrap().capture = None,
            CaptureOutcome::Continue => self.schedule_timer(),
        }
        self.dirty = true;
    }

    pub(crate) fn shortcut_capture_deadline(&self) -> Option<std::time::Instant> {
        self.settings.as_ref()?.capture.as_ref()?.deadline
    }

    pub(crate) fn expire_shortcut_capture(&mut self, now: std::time::Instant) {
        if self.shortcut_capture_deadline().is_some_and(|deadline| now >= deadline) { self.finish_shortcut_capture(); }
    }

    fn adjust_setting(&mut self, setting: &Setting, delta: i32) {
        if !self.setting_enabled(setting) { return; }
        if delta == 0 && setting.control.dropdown() { return self.open_choice_menu(setting); }
        if is_font_weight(setting.key) {
            self.open_choice_menu(setting);
            let Some(menu) = self.settings.as_ref().and_then(|page| page.choice_menu.as_ref()) else { return };
            let next = menu.index.saturating_add_signed(delta as isize).min(menu.len() - 1);
            if next != menu.index { self.accept_choice(next); }
            return;
        }
        match setting.control {
            Control::Toggle => {
                let on = if delta == 0 { get(&self.config, setting.key).and_then(|v| v.as_bool()) != Some(true) } else { delta > 0 };
                self.apply_setting(setting.key, Value::Boolean(on));
            }
            Control::Choice(_) | Control::Schemes | Control::Profiles => {
                let options = self.setting_options(setting.control);
                if options.is_empty() {
                    return;
                }
                let current = match get(&self.config, setting.key) {
                    Some(Value::String(v)) => options.iter().position(|(o, _)| o.eq_ignore_ascii_case(&v)),
                    _ => None,
                };
                let n = options.len() as i32;
                let next = match current {
                    Some(at) => (at as i32 + if delta < 0 { -1 } else { 1 }).rem_euclid(n),
                    None => 0,
                } as usize;
                self.apply_setting(setting.key, Value::String(options[next].0.clone()));
            }
            Control::Number { step, .. } | Control::Percent { step, .. } => {
                let now = match get(&self.config, setting.key) {
                    Some(Value::Integer(n)) => n as f64,
                    Some(Value::Float(f)) => f,
                    _ => return,
                };
                self.set_number(setting, ((now + step * delta as f64) / step).round() * step);
            }
            Control::Text | Control::Color | Control::StringList | Control::Table | Control::Font { .. } => self.begin_edit(),
            Control::Run { action: Action::CheckForUpdates, .. } if self.settings.as_ref().is_some_and(SettingsPage::application_page) => self.application_update(),
            Control::Run { action, .. } => self.run(action.clone()),
            Control::ReadOnly(_) => {}
        }
    }

    pub(super) fn open_choice_menu(&mut self, setting: &Setting) {
        let current = get(&self.config, setting.key);
        let mut numbers = None;
        let (options, index) = if is_font_weight(setting.key) {
            let terminal = &self.config.terminal;
            let stretch = terminal.stretch_value();
            let family = if setting.key == "terminal.font-weight-bold" && !terminal.font_bold.is_empty() { &terminal.font_bold } else { &terminal.font };
            if self.font_faces.as_ref().is_none_or(|(requested, _)| requested != family) {
                self.font_faces = Some((family.clone(), None));
                self.push(Effect::ListFontFaces(family.clone()));
            }
            let faces = self.font_faces.as_ref().and_then(|(_, faces)| faces.as_deref());
            let weight = current.as_ref().and_then(Value::as_integer).unwrap_or(400) as u16;
            let weights = crate::font_faces::weights(faces.unwrap_or_default(), weight, stretch);
            let index = weights.iter().position(|&(w, _)| w == weight).unwrap_or_default();
            (weights.into_iter().map(|(w, installed)| {
                let value = w.to_string();
                let label = if installed || faces.is_none() { value } else { tf("{weight} (not in this font)", &[("weight", &value)]) };
                (Value::Integer(i64::from(w)), label)
            }).collect(), index)
        } else if let Some((min, max, step)) = setting.control.number() {
            let integer = matches!(current, Some(Value::Integer(_)));
            let now = match current { Some(Value::Integer(n)) => n as f64, Some(Value::Float(n)) => n, _ => min };
            let steps = ((max - min) / step).ceil() as usize;
            numbers = Some(NumberOptions { min, max, step, steps, integer, percent: matches!(setting.control, Control::Percent { .. }) });
            (Vec::new(), (((now - min) / step).round() as usize).min(steps))
        } else {
            let options = self.setting_options(setting.control);
            let index = current.as_ref().and_then(Value::as_str).and_then(|v| options.iter().position(|(option, _)| option.eq_ignore_ascii_case(v))).unwrap_or_default();
            (options.into_iter().map(|(value, label)| (Value::String(value), label)).collect::<Vec<_>>(), index)
        };
        if numbers.is_none() && options.is_empty() { return; }
        self.reveal_selected();
        self.list_motion.settings = Default::default();
        if let Some(page) = self.settings.as_mut() {
            page.choice_menu = Some(ChoiceMenu { options, numbers, index, first: index.saturating_sub(3) });
        }
    }

    pub(super) fn step_choice_menu(&mut self, delta: isize) {
        let visible = self.settings_geometry().map_or(1, |geo| geo.suggestions.len().max(1));
        if let Some(menu) = self.settings.as_mut().and_then(|page| page.choice_menu.as_mut()) {
            menu.index = menu.index.saturating_add_signed(delta).min(menu.len() - 1);
            menu.first = menu.first.min(menu.index).max((menu.index + 1).saturating_sub(visible));
        }
    }

    pub(super) fn accept_choice(&mut self, index: usize) {
        let Some(page) = self.settings.as_mut() else { return };
        let Some(menu) = page.choice_menu.take() else { return };
        if let Some((setting, value)) = page.current().zip(menu.value(index)) {
            if self.setting_enabled(setting) { self.apply_setting(setting.key, value); }
        }
    }

    fn choice_menu_key(&mut self, key: Key) -> bool {
        let Some(page) = self.settings.as_mut() else { return false };
        let Some(index) = page.choice_menu.as_ref().map(|menu| menu.index) else { return false };
        match key {
            Key::Escape | Key::Tab => page.choice_menu = None,
            Key::Enter => self.accept_choice(index),
            Key::Up => self.step_choice_menu(-1),
            Key::Down => self.step_choice_menu(1),
            Key::PageUp => self.step_choice_menu(-8),
            Key::PageDown => self.step_choice_menu(8),
            Key::Home => self.step_choice_menu(isize::MIN),
            Key::End => self.step_choice_menu(isize::MAX),
            Key::Backspace if page.current().is_some_and(|setting| setting.control.number().is_some()) => {
                page.choice_menu = None;
                page.editing = page.current().map(|s| InlineEdit::setting(&self.config, s.key, String::new()));
            }
            _ => {}
        }
        true
    }

    fn set_number(&mut self, setting: &Setting, wanted: f64) {
        let Some((min, max, _)) = setting.control.number() else { return };
        if !wanted.is_finite() { return; }
        let wanted = wanted.clamp(min, max);
        let value = match get(&self.config, setting.key) {
            Some(Value::Integer(_)) => Value::Integer(wanted.round() as i64),
            _ => Value::Float((wanted * 1000.0).round() / 1000.0),
        };
        self.apply_setting(setting.key, value);
    }

    pub(super) fn begin_edit(&mut self) {
        let Some(setting) = self.settings.as_ref().and_then(|p| p.current()) else { return };
        if !setting.control.editable() { return; }
        let text = self.setting_text(setting);
        if matches!(setting.control, Control::Font { .. }) {
            self.reveal_selected();
            self.list_motion.settings = Default::default();
        }
        if let Some(p) = self.settings.as_mut() {
            p.editing = Some(InlineEdit::setting(&self.config, setting.key, text));
            p.font_replace = matches!(setting.control, Control::Font { .. });
            p.font_matches.clear();
            p.font_index = 0;
        }
        self.filter_fonts();
        self.dirty = true;
    }

    pub(crate) fn filter_fonts(&mut self) {
        let Some(page) = self.settings.as_mut() else { return };
        let Some(Control::Font { monospace }) = page.current().map(|s| s.control) else { return };
        if !page.editing_current() { return; }
        let Some(InlineEdit::Setting { text, .. }) = &page.editing else { return };
        page.font_matches.clear();
        page.font_index = 0;
        let existing = page.font_replace.then_some(text.as_str()).filter(|value| !value.is_empty());
        let query = if page.font_replace { String::new() } else { text.to_lowercase() };
        let families = if monospace { &self.monospace_fonts } else { &self.all_fonts };
        page.font_matches.extend(existing.into_iter().chain(families.iter().map(String::as_str).filter(|family| {
            existing.is_none_or(|value| !family.eq_ignore_ascii_case(value)) && (query.is_empty() || family.to_lowercase().contains(&query))
        })).take(8).map(str::to_owned));
    }

    fn accept_font(&mut self, index: usize) {
        if let Some(page) = self.settings.as_mut() {
            if let Some(name) = page.font_matches.get(index) {
                if let Some(edit) = &mut page.editing { edit.text_mut().clone_from(name); }
            }
        }
        self.commit_edit();
    }

    pub(crate) fn focus_setting(&mut self, n: usize) -> bool {
        let Some(page) = self.settings.as_mut().filter(|page| page.deleting_scheme.is_none()) else { return false };
        let Some(&item) = page.shown.get(n) else { return false };
        page.capture = None;
        page.vault_input_interrupted = false;
        if !self.finish_inline_edit() { return false; }
        let Some(page) = self.settings.as_mut() else { return false };
        let Some(n) = page.shown.iter().position(|shown| *shown == item) else { return false };
        if page.sync_row(item).is_none_or(|row| !page.sync.confirming(row)) { page.sync.delete = None; }
        page.selected = n;
        page.focus_visible = true;
        page.notice = None;
        page.deleting = None;
        self.reveal_selected();
        true
    }

    pub(crate) fn write_setting(&mut self, text: &str) {
        self.begin_edit();
        let Some(page) = self.settings.as_mut() else { return };
        let Some(edit) = page.editing.as_mut() else { return };
        *edit.text_mut() = text.chars().filter(|c| !c.is_control()).collect();
        self.commit_edit();
    }

    pub(super) fn finish_inline_edit(&mut self) -> bool {
        self.commit_edit();
        !self.settings.as_ref().is_some_and(|page| page.editing.is_some())
    }

    pub(crate) fn commit_edit(&mut self) {
        let unchanged = self.settings.as_ref().is_some_and(|page| {
            let Some(InlineEdit::Setting { target, text }) = &page.editing else { return false };
            page.current().is_some_and(|s| target.id == s.key && *text == self.setting_text(s))
        });
        let Some(page) = self.settings.as_mut() else { return };
        page.choice_menu = None;
        page.font_matches.clear();
        page.font_replace = false;
        if page.editing.is_none() { return; }
        if !page.editing_current() && !page.restore_edit() {
            page.notice = Some(t("This field is unavailable. Press Esc to discard the draft.").into());
            return;
        }
        let Some(InlineEdit::Setting { target, .. }) = &page.editing else {
            page.editing = None;
            return;
        };
        let Some(setting) = page.current() else { return };
        if unchanged {
            page.editing = None;
            self.dirty = true;
            return;
        }
        if target.resolve(&get(&self.config, setting.key)).is_none() {
            page.notice = Some(t("This setting changed. Press Esc to discard the draft.").into());
            return;
        }
        let Some(InlineEdit::Setting { target, text }) = page.editing.take() else { return };
        match setting.control {
            Control::Text if setting.key == "appearance.global-hotkey" && !text.trim().is_empty() && Chord::parse(text.trim()).is_none() => {
                page.notice = Some(t("Enter a shortcut such as Ctrl-` or leave the field empty").into());
                page.editing = Some(InlineEdit::Setting { target, text });
            }
            Control::Text if setting.key == "terminal.word-separator" => self.apply_setting(setting.key, Value::String(text)),
            Control::Text | Control::Font { .. } => self.apply_setting(setting.key, Value::String(text.trim().to_owned())),
            Control::Table => {
                let value = toml::from_str::<toml::Table>(&format!("tables = {text}")).ok()
                    .filter(|table| table.len() == 1).and_then(|mut t| t.remove("tables"))
                    .filter(|v| v.clone().try_into::<std::collections::BTreeMap<String, crate::key_tables::KeyTable>>()
                        .is_ok_and(|tables| tables.iter().all(|(name, table)| !name.trim().is_empty() && table.invalid().next().is_none())));
                if let Some(value) = value { self.apply_setting(setting.key, value); }
                else {
                    page.notice = Some(t("Enter named tables with valid actions and shortcuts").into());
                    page.editing = Some(InlineEdit::Setting { target, text });
                }
            }
            Control::StringList if setting.key == "terminal.font-ranges" => {
                let array = toml::from_str::<toml::Table>(&format!("ranges = {text}")).ok()
                    .filter(|table| table.len() == 1).and_then(|mut table| table.remove("ranges"))
                    .filter(|v| v.clone().try_into::<Vec<crate::font_faces::FontRange>>().is_ok_and(|ranges| ranges.iter().all(|r| r.bounds().is_some())));
                if let Some(array) = array { self.apply_setting(setting.key, array); }
                else {
                    page.notice = Some(t("Enter font ranges with valid Unicode bounds and family names").into());
                    page.editing = Some(InlineEdit::Setting { target, text });
                }
            }
            Control::StringList if setting.key == "quick-select.patterns" || (setting.key == "palette.hidden-commands" && text.trim_start().starts_with('[')) => {
                if let Some(array) = crate::setting_edit::string_array(&text) {
                    self.apply_setting(setting.key, array);
                } else {
                    page.notice = Some(if setting.key == "quick-select.patterns" { t("Enter a TOML array of quoted patterns") } else { t("Enter a TOML array of quoted command IDs") }.into());
                    page.editing = Some(InlineEdit::Setting { target, text });
                }
            }
            Control::StringList => {
                let values = text.split(',').map(str::trim).filter(|value| !value.is_empty()).map(|value| Value::String(value.to_owned())).collect();
                self.apply_setting(setting.key, Value::Array(values));
            }
            Control::Color => {
                let text = text.trim();
                if text.is_empty() || color_value(text).is_some() {
                    self.apply_setting(setting.key, Value::String(text.to_owned()));
                } else if let Some(page) = self.settings.as_mut() {
                    page.notice = Some(t("Enter a color as #RRGGBB").into());
                }
            }
            Control::Number { .. } | Control::Percent { .. } => {
                let percent = matches!(setting.control, Control::Percent { .. });
                match text.trim().trim_end_matches('%').replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite()) {
                    Some(v) => self.set_number(setting, if percent { v / 100.0 } else { v }),
                    None if text.trim().is_empty() => {}
                    None => {
                        let (min, max, _) = setting.control.number().unwrap_or_default();
                        let limit = |v: f64| if percent { format!("{:.0}%", v * 100.0) } else { number_text(v) };
                        page.notice = Some(tf("Enter a number from {min} to {max}", &[("min", &limit(min)), ("max", &limit(max))]));
                        page.editing = Some(InlineEdit::Setting { target, text });
                    }
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn activate_vault_row(&mut self, row: VaultRow) {
        let Some(page) = self.settings.as_ref() else { return };
        let kind = match row {
            VaultRow::Create => DialogKind::Create,
            VaultRow::Unlock => DialogKind::Unlock(AfterUnlock::Close),
            VaultRow::Manage => DialogKind::Manage,
            VaultRow::Import => DialogKind::Import,
            VaultRow::Entry(i) => DialogKind::Entry(page.vault.entries[i].clone()),
        };
        self.open_vault_dialog(kind);
    }

    fn open_settings_pages(&mut self) -> bool {
        let Some(page) = self.settings.as_ref() else { return false };
        if page.capture.is_some() || page.vault_input_interrupted || page.vault_dialog.is_some() || page.editor.is_some()
            || page.group_editor.is_some() || page.scheme_editor.is_some() || page.deleting_scheme.is_some() { return false; }
        let current = page.page;
        let Some(anchor) = self.settings_geometry().and_then(|geo| geo.page_menu) else { return false };
        if self.finish_inline_edit() { self.open_page_menu(current, anchor.x, anchor.bottom()); }
        true
    }

    pub(crate) fn settings_key(&mut self, key: Key, mods: Mods) {
        if crate::menu::is_menu_key(key, mods) && self.open_settings_pages() { return; }
        if self.extensions_key(key, mods) { return; }
        if self.config_editor_key(key, mods) {
            self.dirty = true;
            return;
        }
        let Some(page) = self.settings.as_mut() else { return };
        self.dirty = true;
        if page.capture.is_some() {
            return self.capture_key(key, mods);
        }
        if page.vault_input_interrupted {
            if mods == Mods::NONE && matches!(key, Key::Escape | Key::Tab | Key::Enter) {
                page.cancel_vault_input();
            }
            return;
        }
        if page.vault_dialog.is_some() {
            return self.vault_dialog_key(key, mods);
        }
        if page.editor.is_some() || page.group_editor.is_some() {
            return self.profile_modal_key(key, mods);
        }
        if page.scheme_editor.is_some() {
            return self.scheme_editor_key(key, mods);
        }
        if self.choice_menu_key(key) { return; }
        if key == Key::Char('H') && mods.ctrl && self.settings.as_ref().is_some_and(|p| PAGES.get(p.page) == Some(&PROFILES) && !p.profiles_advanced && !p.editing()) {
            self.swallow_chord = Some(key);
            return self.toggle_hidden_profile_filter();
        }
        if self.scheme_bar_key(key, mods) {
            return;
        }
        if self.sync_settings_key(key, mods) { return; }
        if key == Key::F(2) && mods == Mods::NONE && self.open_scheme_editor() {
            return;
        }
        let Some(page) = self.settings.as_mut() else { return };
        match (key, page.current_item().filter(|_| !page.editing()).and_then(|item| page.vault_at(item))) {
            (Key::Delete, Some(VaultRow::Entry(i))) => {
                let entry = page.vault.entries[i].clone();
                return self.open_vault_dialog(DialogKind::Delete(entry));
            }
            (Key::Enter, Some(row)) => return self.activate_vault_row(row),
            _ => {}
        }
        if !page.editing() && page.current_item().and_then(|i| page.tree_at(i)).is_some() && self.profile_tree_key(key, mods) {
            return;
        }
        let Some(page) = self.settings.as_mut() else { return };
        let previous_scroll = page.scroll;
        if key != Key::Other {
            page.notice = None;
        }
        let first_shown = !page.focus_visible && page.selected == 0 && page.current_item().is_some_and(|i| page.tree_at(i).is_none() && page.sync_row(i).is_none());
        if matches!(key, Key::Up | Key::Down | Key::Tab | Key::PageUp | Key::PageDown | Key::Home | Key::End) {
            page.focus_visible = true;
        }
        if page.editing.is_some() {
            match key {
                Key::Escape => {
                    page.editing = None;
                    page.font_matches.clear();
                    page.font_replace = false;
                }
                Key::Up | Key::Down if !page.font_matches.is_empty() => {
                    page.font_index = if key == Key::Up { page.font_index.saturating_sub(1) } else { (page.font_index + 1).min(page.font_matches.len() - 1) };
                }
                Key::Enter if !page.font_matches.is_empty() => {
                    let index = page.font_index;
                    self.accept_font(index);
                }
                Key::Enter | Key::Tab => self.commit_edit(),
                Key::Backspace => {
                    let replace = std::mem::take(&mut page.font_replace);
                    if let Some(t) = page.editing.as_mut().map(InlineEdit::text_mut) {
                        if mods.ctrl || replace {
                            t.clear();
                        } else {
                            t.pop();
                        }
                    }
                    self.filter_fonts();
                }
                Key::Char('V') if mods.ctrl => self.request_paste(),
                _ => {}
            }
            return;
        }
        let current = page.current();
        if let Some(action) = page.current_shortcut().filter(|_| shortcut_edit_key(key, mods)) {
            match key {
                Key::Enter | Key::Insert => {
                    page.capture = Some(Capture::new(action, if key == Key::Insert { Target::Add } else { Target::Replace }));
                    return;
                }
                Key::Delete if mods.shift => return self.set_shortcuts(action, None),
                Key::Delete => return self.set_shortcuts(action, Some(Vec::new())),
                _ => {}
            }
        }
        match key {
            Key::Down if mods.alt => {
                if let Some(setting) = current.filter(|setting| setting.control.dropdown()) { self.adjust_setting(setting, 0); }
            }
            Key::F(2) if mods == Mods::NONE => {
                if current.is_some_and(|setting| setting.control.number().is_some() && self.setting_enabled(setting)) { self.begin_edit(); }
            }
            Key::Escape if !page.query.is_empty() => {
                page.query.clear();
                page.refilter();
                self.list_motion.settings = Default::default();
            }
            Key::Escape => return self.close_settings(),
            Key::Up => page.step(-1),
            Key::Down | Key::Tab if first_shown => {}
            Key::Down | Key::Tab => page.step(1),
            Key::PageUp if mods.ctrl => {
                let k = (page.page + PAGES.len() - 1) % PAGES.len();
                return self.show_settings_page(k);
            }
            Key::PageDown if mods.ctrl => {
                let k = (page.page + 1) % PAGES.len();
                return self.show_settings_page(k);
            }
            Key::PageUp => page.step(-6),
            Key::PageDown => page.step(6),
            Key::Home => page.step(isize::MIN / 2),
            Key::End => page.step(isize::MAX / 2),
            Key::Backspace => {
                if mods.ctrl {
                    page.query.clear();
                } else {
                    page.query.pop();
                }
                page.focus_visible = false;
                page.refilter();
                self.list_motion.settings = Default::default();
            }
            Key::Enter => {
                if page.restart_pending && page.selected == page.shown.len() {
                    self.push(Effect::Restart);
                } else if let Some(s) = current {
                    self.adjust_setting(s, 0);
                } else if let Some(scheme) = page.current_item().and_then(|i| page.scheme_at(i)) {
                    let name = scheme.name.clone();
                    self.apply_settings_scheme(name);
                }
            }
            Key::Left | Key::Right if mods.ctrl && !page.searching() && PAGES[page.page] == PROFILES => {
                return self.show_profiles_tab(key == Key::Right);
            }
            Key::Left | Key::Right => {
                if let Some(s) = current {
                    self.adjust_setting(s, if key == Key::Left { -1 } else { 1 });
                }
            }
            Key::Char('V') if mods.ctrl => self.request_paste(),
            _ => {}
        }
        self.reveal_selected();
        if crate::list_motion::scroll_key(key) {
            let (animate, now) = (self.animations(), self.clock());
            if let Some(page) = self.settings.as_ref() {
                self.list_motion.settings.retarget(previous_scroll, page.scroll, animate, now);
            }
        }
    }

    pub(crate) fn settings_text(&mut self, text: &str) {
        if self.vault_dialog_text(text) { return; }
        let Some(page) = self.settings.as_ref() else { return };
        if page.vault_input_interrupted || page.deleting_scheme.is_some() { return; }
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return;
        }
        if self.extensions_text(&clean) { return; }
        if self.config_editor_text(&clean) { return; }
        let Some(page) = self.settings.as_mut() else { return };
        if let Some(editor) = page.scheme_editor.as_mut() {
            editor.insert(&clean);
            self.dirty = true;
            return;
        }
        if let Some(editor) = page.editor.as_mut() {
            editor.insert(&clean);
            self.dirty = true;
            return;
        }
        if let Some(group) = page.group_editor.as_mut() {
            if matches!(group.focus, 0 | 2 | 3) {
                group.fields[group.focus].push_str(&clean);
                group.error.clear();
            }
            self.dirty = true;
            return;
        }
        let numeric = page.current().is_some_and(|setting| setting.control.number().is_some());
        if let Some(menu) = &page.choice_menu {
            let index = menu.index;
            if numeric && clean.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '%')) {
                page.choice_menu = None;
                page.editing = page.current().map(|s| InlineEdit::setting(&self.config, s.key, clean));
            } else {
                let prefix = clean.to_lowercase();
                let len = menu.options.len();
                if let Some(next) = (1..=len).map(|step| (index + step) % len).find(|&i| menu.options[i].1.to_lowercase().starts_with(&prefix)) {
                    self.step_choice_menu(next as isize - index as isize);
                }
            }
            self.dirty = true;
            return;
        }
        match page.editing.as_mut() {
            Some(edit) => {
                let buffer = edit.text_mut();
                if std::mem::take(&mut page.font_replace) { buffer.clear(); }
                buffer.push_str(&clean);
                self.filter_fonts();
            }
            None => {
                page.query.push_str(&clean);
                page.focus_visible = false;
                page.refilter();
                self.list_motion.settings = Default::default();
            }
        }
        self.dirty = true;
    }

    fn settings_scrollbar(&self, geo: &SettingsGeometry) -> Option<(Scrollbar, f32)> {
        let page = self.settings.as_ref()?;
        let scale = self.ui();
        if page.extensions_page() {
            let layout = page.extensions.layout(geo.list, scale, &self.extension_rows(page));
            return Some((layout.scrollbar?, page.extensions.scroll.clamp(0.0, layout.maximum)));
        }
        if self.config_editor_layout().is_some() || page.vault_dialog.is_some() || page.editor.is_some()
            || page.group_editor.is_some() || page.scheme_editor.is_some()
        {
            return None;
        }
        let bar = geo.scrollbar(scale)?;
        let visible = self.list_motion.settings.presented(page.scroll, bar.maximum).clamp(0.0, bar.maximum);
        Some((bar, visible))
    }

    fn set_settings_scroll(&mut self, value: f32) {
        if let Some(page) = self.settings.as_mut() {
            if page.extensions_page() {
                page.extensions.scroll = value;
            } else {
                page.scroll = value;
                self.list_motion.settings = Default::default();
            }
            self.dirty = true;
        }
    }

    fn start_settings_scrollbar(&mut self, geo: &SettingsGeometry, x: f32, y: f32) -> bool {
        let Some((bar, scroll)) = self.settings_scrollbar(geo).filter(|(bar, _)| bar.track.contains(x, y)) else { return false };
        let thumb = bar.thumb(scroll);
        let (grab, next) = if y >= thumb.y && y < thumb.bottom() {
            (y - bar.thumb_top(scroll), scroll)
        } else {
            (thumb.h / 2.0, bar.scroll_at(y, thumb.h / 2.0))
        };
        self.set_settings_scroll(next);
        self.drag = Drag::SettingsScrollbar { page: self.settings.as_ref().unwrap().page, grab };
        true
    }

    pub(crate) fn drag_settings_scrollbar(&mut self, page: usize, grab: f32, y: f32) {
        if self.settings.as_ref().is_none_or(|settings| settings.page != page) {
            self.drag = Drag::None;
            return;
        }
        if let Some((bar, _)) = self.settings_viewport(self.clock()).and_then(|geo| self.settings_scrollbar(&geo)) {
            self.set_settings_scroll(bar.scroll_at(y, grab));
        }
    }

    pub(crate) fn settings_click(&mut self, x: f32, y: f32) {
        let Some(geo) = self.presented_settings() else { return };
        let scale = self.ui();
        self.dirty = true;
        if self.vault_dialog_click(geo.page, x, y) || self.profile_modal_click(geo.page, x, y) || self.scheme_editor_click(geo.page, x, y) { return; }
        if geo.scheme_bar.is_some_and(|bar| self.scheme_edit_click(bar, x, y)) { return; }
        if geo.scheme_bar.is_some_and(|bar| self.scheme_bar_click(bar, x, y)) { return; }
        if let Some(page) = self.settings.as_mut() {
            page.capture = None;
            page.vault_input_interrupted = false;
            page.focus_visible = false;
        }
        if let Some(&(index, _)) = geo.suggestions.iter().find(|(_, r)| r.contains(x, y)) {
            return if self.settings.as_ref().is_some_and(|page| page.choice_menu.is_some()) { self.accept_choice(index) } else { self.accept_font(index) };
        }
        if geo.show_hidden.is_some_and(|r| r.contains(x, y)) { return self.toggle_hidden_profile_filter(); }
        if geo.field.contains(x, y) {
            self.extension_search_focus();
            self.config_editor.focus = None;
            self.config_editor.cancel_paste();
            if !self.finish_inline_edit() { return; }
            if geo.clear.contains(x, y) {
                if let Some(page) = self.settings.as_mut().filter(|page| !page.query.is_empty()) {
                    self.primary.reset_field();
                    page.query.clear();
                    if page.extensions_page() { page.extensions.scroll = 0.0; page.extensions.focus = None; }
                    else { page.refilter(); self.list_motion.settings = Default::default(); }
                }
            }
            return;
        }
        if geo.page_menu.is_some_and(|r| r.contains(x, y)) {
            self.open_settings_pages();
            return;
        }
        if geo.restart.is_some_and(|r| r.contains(x, y)) {
            if !self.finish_inline_edit() { return; }
            if self.restart_pending() { self.push(Effect::Restart); }
            return;
        }
        if let Some(k) = geo.pages.iter().position(|r| r.contains(x, y)) {
            if !self.finish_inline_edit() { return; }
            return self.show_settings_page(k);
        }
        if let Some(k) = geo.profile_tabs.and_then(|tabs| tabs.iter().position(|r| r.contains(x, y))) {
            return self.show_profiles_tab(k == 1);
        }
        if self.start_settings_scrollbar(&geo, x, y) { return; }
        if !geo.list.contains(x, y) {
            return self.commit_edit();
        }
        if self.extensions_click(geo.list, x, y) || self.config_editor_click(x, y) { return; }
        let Some(row) = geo.rows.iter().rev().find(|r| r.rect.contains(x, y)).copied() else { return self.commit_edit() };
        let n = match row.kind {
            RowKind::Item(n) => n,
            RowKind::Section(_) => return self.commit_edit(),
        };
        let editing_same = self.settings.as_ref().is_some_and(|p| p.selected == n && p.editing_current());
        let menu_same = self.settings.as_ref().is_some_and(|p| p.selected == n && p.choice_menu.is_some());
        let item = self.settings.as_ref().and_then(|p| p.shown.get(n).copied());
        if self.sync_settings_click(item, row, x, y, editing_same) { return; }
        if editing_same && row.control.contains(x, y) { return; }
        if !self.finish_inline_edit() { return; }
        if menu_same && row.control.contains(x, y) { return; }
        let Some(page) = self.settings.as_mut() else { return };
        let Some(n) = page.shown.iter().position(|i| Some(*i) == item) else { return };
        page.selected = n;
        page.notice = None;
        let item = page.shown[n];
        if let Some(row) = page.vault_at(item) {
            return self.activate_vault_row(row);
        }
        if let Some(scheme) = page.scheme_at(item) {
            let name = scheme.name.clone();
            return self.apply_settings_scheme(name);
        }
        if page.tree_at(item).is_some() {
            page.deleting = None;
            return self.profile_tree_click(item, row.rect, x, y);
        }
        if let Some(action) = page.shortcut(page.shown[n]) {
            let (dx, dy) = (x - row.rect.x, y - row.rect.y);
            let mut target = Target::Replace;
            if let Some(layout) = page.shortcut_rows.get(&item) {
                if dx >= 14.0 * scale && dx <= 14.0 * scale + layout.id_width && dy >= layout.hint_top && dy <= layout.hint_top + 16.0 * scale {
                    self.push(Effect::SetClipboard(self.redact_output(action.id())));
                    return self.toast(t("Action ID copied").into(), std::time::Duration::from_secs(2));
                }
                if let Some((i, (_, chip))) = layout.chips.iter().enumerate().find(|(_, (_, chip))| chip.contains(dx, dy)) {
                    let mut keys: Vec<_> = self.keymap.bindings_of(&action).map(format_binding).collect();
                    if i < keys.len() {
                        if dx >= chip.right() - 18.0 * scale {
                            keys.remove(i);
                            return self.set_shortcuts(action, Some(keys));
                        }
                        let revision = self.keymap.bindings_of(&action).nth(i).unwrap().clone();
                        target = Target::Chip(crate::ui_target::Target { id: i, revision });
                    }
                }
            }
            page.capture = Some(Capture::new(action, target));
            return;
        }
        let setting = &SETTINGS[page.shown[n]];
        if setting.control.whole_card() && self.drag == Drag::None { self.drag = Drag::SettingsCard(item); }
        if row.control.contains(x, y) || setting.control.whole_card() { self.adjust_setting(setting, 0); }
    }

    pub(crate) fn settings_wheel(&mut self, dy: f32, pixels: Option<f32>) {
        if self.settings.as_ref().is_some_and(|page| page.choice_menu.is_some()) {
            let steps = pixels.map_or(dy * 3.0, |pixels| pixels / (26.0 * self.ui()));
            self.step_choice_menu(-((steps.signum() * steps.abs().ceil()) as isize));
            self.dirty = true;
            return;
        }
        if self.vault_dialog_wheel(dy) || self.config_editor_wheel(dy) || self.profile_modal_wheel(dy) { return; }
        let Some(geo) = self.settings_target() else { return };
        if self.scheme_editor_wheel(geo.page, dy) { return; }
        if self.extensions_scroll(geo.list, -dy * 60.0 * self.ui()) { return; }
        let step = 60.0 * self.ui();
        let (animate, now) = (self.animations(), self.clock());
        let Some(page) = self.settings.as_mut() else { return };
        let animate = animate && !page.editing();
        page.scroll = self.list_motion.settings.wheel(geo.scroll, (geo.height - geo.list.h).max(0.0), dy * step, pixels, animate, now);
        self.dirty = true;
    }
}
