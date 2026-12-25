use super::editor::ProfileEditor;
use super::layout::{choice_trigger, editor_layout, field_control, profile_editor_layout, row_action, EditorHit, EditorLayout};
use super::{delete_group, ChoiceMenu, GroupEditor, Header, TreeKind};
use crate::app::{App, Effect, SETTINGS_PANE};
use crate::builtin_sources::BuiltinSource;
use crate::config::Config;
use crate::i18n::{t, tf};
use crate::input::{Key, Mods};
use crate::overlay::{OverlayKind, Pick};
use crate::profile::{Profile, ProfileKind};
use crate::settings::{ProfileRow, SettingsPage};
use aster_gfx::render::Rect;

fn templates() -> [(&'static str, &'static str); 5] {
    [("local", t("Local shell")), ("ssh", t("SSH connection")), ("serial", t("Serial port")), ("telnet", t("Telnet")), ("tcp", t("TCP"))]
}

pub(crate) fn profile_templates() -> Vec<Pick> {
    templates().into_iter().map(|(id, name)| Pick { value: id.into(), label: name.into(), ..Default::default() }).collect()
}

pub(crate) fn profile_creation() -> Vec<Pick> {
    [("profile", t("New profile")), ("group", t("New group"))].into_iter()
        .map(|(value, label)| Pick { label: label.into(), value: value.into(), ..Default::default() }).collect()
}

pub(crate) fn profile_icons() -> Vec<Pick> {
    [
        ("", t("Automatic")), ("$", t("Terminal")), ("↗", t("SSH connection")), ("#", t("Serial port")),
        ("⌁", t("Network")), ("▣", t("Folder")), ("★", t("Star")), ("◆", t("Diamond")), ("●", t("Circle")),
    ].into_iter().map(|(icon, label)| Pick {
        label: label.into(), value: icon.into(), badge: icon.into(), ..Default::default()
    }).collect()
}

impl SettingsPage {
    pub(crate) fn tree_label<'a>(&'a self, kind: &'a TreeKind) -> &'a str {
        match kind {
            TreeKind::Profile(k) => &self.profiles[*k].name,
            TreeKind::Header(header) => header.label(&self.groups),
            TreeKind::DefaultsHeader => t("Defaults for each type"),
            TreeKind::NewProfile => t("Create"),
            TreeKind::NewGroup => t("New group"),
            TreeKind::Defaults(kind) => kind.label(),
        }
    }

    pub(crate) fn profile_layout(&self, area: Rect, s: f32) -> Option<EditorLayout> {
        if let Some(editor) = &self.editor {
            Some(profile_editor_layout(area, s, editor))
        } else {
            self.group_editor.as_ref().map(|group| editor_layout(area, s, 0, 8, group.focus))
        }
    }

    pub(crate) fn profile_choice(&self) -> Option<(usize, &ChoiceMenu)> {
        if let Some(editor) = &self.editor {
            editor.choice.as_ref().map(|menu| (editor.focus, menu))
        } else {
            let group = self.group_editor.as_ref()?;
            group.choice.as_ref().map(|menu| (group.focus, menu))
        }
    }

    fn profile_choice_slot(&mut self) -> Option<&mut Option<ChoiceMenu>> {
        if let Some(editor) = &mut self.editor { Some(&mut editor.choice) }
        else { self.group_editor.as_mut().map(|group| &mut group.choice) }
    }

    fn select_tree(&mut self, kind: &TreeKind) {
        if let Some(at) = self.shown.iter().position(|&i| self.tree_at(i).is_some_and(|r| &r.kind == kind)) {
            self.selected = at;
        }
    }

    fn select_profile_id(&mut self, id: &str) {
        if let Some(at) = self.shown.iter().position(|&i| self.profile_at(i).is_some_and(|r| r.id == id)) {
            self.selected = at;
        }
    }
}

fn inherited_defaults() -> String { t("Cannot clear type defaults set in multiple layers or an included file").into() }

impl App {
    pub(crate) fn tree_action_label(&self, page: &SettingsPage, kind: &TreeKind) -> Option<&'static str> {
        match kind {
            TreeKind::Profile(_) => Some(t("Open")),
            TreeKind::Header(Header::Source(source)) => Some(if self.config.builtin_profiles.show && source.enabled(&self.config.builtin_profiles) { t("Hide") } else { t("Show") }),
            TreeKind::Header(header) => header.group_index(&page.groups).map(|_| t("Edit")),
            TreeKind::Defaults(_) => Some(t("Edit")),
            TreeKind::DefaultsHeader | TreeKind::NewProfile | TreeKind::NewGroup => None,
        }
    }

    pub(crate) fn profile_rows(&self) -> Vec<ProfileRow> {
        let default = self.default_profile_ref().map(|p| p.id.clone());
        let mut rows: Vec<_> = self.profiles.iter().enumerate().map(|(i, p)| {
            let (badge, tint) = self.profile_badge(i);
            let detail = match p.kind() {
                ProfileKind::Layout => String::new(),
                ProfileKind::Ssh => format!("ssh {}", p.ssh.as_deref().unwrap_or_default()),
                ProfileKind::Serial => format!("serial {}", p.serial.as_deref().unwrap_or_default()),
                ProfileKind::Socket => p.socket.clone().unwrap_or_default(),
                ProfileKind::Local => {
                    let mut detail = p.command.clone();
                    for (i, arg) in p.args.iter().enumerate() {
                        detail.push(' ');
                        detail.push_str(if i > 0 && p.args[i - 1].eq_ignore_ascii_case("-EncodedCommand") { "…" } else { arg });
                    }
                    detail
                }
            };
            ProfileRow {
                id: p.id.clone(), name: p.name.clone(), group: p.group.clone(), badge: badge.into_owned(), tint, detail, layout: p.layout.is_some(),
                source: BuiltinSource::of(p),
                default: default.as_deref() == Some(&p.id), hidden: self.config.profile_hidden(p),
            }
        }).collect();
        rows.sort_by_key(|r| r.source.is_some());
        rows
    }

    pub(crate) fn sync_profile_page(&mut self) {
        self.sync_action_rows(true);
    }

    pub(crate) fn sync_dynamic_shortcuts(&mut self) {
        self.sync_action_rows(false);
    }

    fn sync_action_rows(&mut self, refresh_profiles: bool) {
        if self.settings.is_none() && self.settings_stash.is_none() { return; }
        let rows = refresh_profiles.then(|| self.profile_rows());
        let profile_actions = self.dynamic_actions();
        let Some(page) = self.settings.as_mut().or(self.settings_stash.as_mut()) else { return };
        let item = page.current_item();
        let shortcut = page.current_shortcut();
        let profile = item.and_then(|i| page.profile_at(i)).map(|r| r.id.clone());
        let kind = item.and_then(|i| page.tree_at(i)).map(|r| r.kind.clone());
        let (selected, scroll) = (page.selected, page.scroll);
        if let Some(rows) = rows {
            page.profiles = rows;
            page.groups.clone_from(&self.config.groups);
        }
        if page.capture.as_ref().is_some_and(|capture| matches!(&capture.action,
            crate::keymap::Action::ActivateKeyTable(name) if !self.config.key_tables.contains_key(name))) {
            page.capture = None;
        }
        page.profile_actions = profile_actions;
        page.refilter();
        if page.editing.is_some() { return; }
        page.selected = selected.min(page.shown.len().saturating_sub(1));
        page.scroll = scroll;
        if let Some(action) = shortcut {
            if let Some(at) = page.shown.iter().position(|&i| page.shortcut(i).as_ref() == Some(&action)) { page.selected = at; }
        } else if let Some(id) = profile { page.select_profile_id(&id); }
        else if let Some(kind) = kind { page.select_tree(&kind); }
    }

    fn detected_serial_ports(&self) -> Vec<String> {
        self.profiles.iter().filter(|p| p.builtin).filter_map(|p| p.serial.as_deref())
            .filter_map(|s| aster_proto::serial::parse(s).ok().map(|spec| spec.port)).collect()
    }

    fn open_profile_form(&mut self, profile: Profile, original: Option<String>, template: bool) {
        let ports = self.detected_serial_ports();
        let mut editor = ProfileEditor::profile(profile, original, &self.config, &self.scheme_names(), &ports);
        editor.set_jump_profiles(&self.profiles);
        editor.set_algorithm_catalog(self.ssh_algorithm_catalog.clone());
        self.ssh_editor_request = self.ssh_editor_request.wrapping_add(1);
        if template { editor.select_tab(1); }
        if let Some(page) = &mut self.settings {
            page.defaults_kind = None;
            page.editor = Some(editor);
        }
        self.dirty = true;
    }

    pub(crate) fn edit_profile_settings_row(&mut self, id: &str) {
        let source = self.config.profiles.iter().find(|p| p.id == id);
        let Some(mut profile) = source.or_else(|| self.profiles.iter().find(|p| p.id == id)).cloned() else { return };
        let original = source.map(|p| p.id.clone());
        if original.is_none() {
            profile.name = tf("{name} (copy)", &[("name", &profile.name)]);
        }
        self.open_profile_form(profile, original, false);
    }

    pub(crate) fn edit_profile_template(&mut self, id: &str) {
        if !templates().iter().any(|(key, _)| *key == id) { return; }
        let mut profile = Profile::default();
        match id {
            "local" => {
                if let Some(shell) = self.profiles.iter().find(|p| p.builtin && p.is_local() && !p.elevated && !p.command.is_empty()) {
                    profile = shell.clone();
                }
            }
            "ssh" => profile.ssh = Some(String::new()),
            "serial" => profile.serial = Some(String::new()),
            "telnet" | "tcp" => profile.socket = Some(format!("{id}://")),
            _ => return,
        }
        profile.name.clear();
        self.open_profile_form(profile, None, true);
    }

    pub(crate) fn create_profile_item(&mut self, item: &str) {
        match item {
            "profile" => self.open_overlay(OverlayKind::ProfileTemplates),
            "group" => self.edit_group(None),
            _ => {}
        }
    }

    pub(crate) fn set_profile_icon(&mut self, icon: String) {
        if let Some(editor) = self.settings.as_mut().and_then(|page| page.editor.as_mut()) {
            editor.set_icon(icon);
        }
    }

    fn open_defaults(&mut self, kind: ProfileKind) {
        let schemes = self.scheme_names();
        let ports = self.detected_serial_ports();
        let Some(page) = self.settings.as_mut() else { return };
        let values = page.group_editor.as_ref().map_or(&self.config.profile_defaults, |g| &g.defaults);
        let mut editor = ProfileEditor::defaults(kind, &kind.defaults(values).cloned().unwrap_or_default(), &self.config, &schemes, &ports);
        editor.set_jump_profiles(&self.profiles);
        editor.set_algorithm_catalog(self.ssh_algorithm_catalog.clone());
        page.editor = Some(editor);
        page.defaults_kind = Some(kind);
        page.deleting = None;
    }

    fn edit_group(&mut self, original: Option<usize>) {
        if let Some(page) = &mut self.settings { page.group_editor = Some(GroupEditor::new(original, &page.groups)); }
    }

    fn activate_tree(&mut self, item: usize, action: bool) {
        let Some(page) = &mut self.settings else { return };
        let Some(row) = page.tree_at(item) else { return };
        match row.kind.clone() {
            TreeKind::Profile(index) => {
                let id = page.profiles[index].id.clone();
                if action {
                    let Some(p) = self.profiles.iter().find(|p| p.id == id).cloned() else { return };
                    let before = self.tabs.len();
                    self.open_tab(p);
                    if self.tabs.len() > before {
                        if let Some(i) = self.tabs.iter().position(|t| t.focus == SETTINGS_PANE) { self.active = i; }
                    }
                } else {
                    self.edit_profile_settings_row(&id);
                }
            }
            TreeKind::Header(h) => {
                if action {
                    if let Header::Source(source) = h {
                        self.toggle_profile_source(source);
                    } else if let Some(i) = h.group_index(&page.groups) {
                        self.edit_group(Some(i));
                    }
                } else {
                    if !page.collapsed.remove(&h) { page.collapsed.insert(h.clone()); }
                    self.profile_collapsed.clone_from(&page.collapsed);
                    page.refilter();
                    page.select_tree(&TreeKind::Header(h));
                    self.reveal_selected();
                }
            }
            TreeKind::NewGroup => self.edit_group(None),
            TreeKind::NewProfile => self.open_overlay(OverlayKind::ProfileCreate),
            TreeKind::Defaults(kind) => self.open_defaults(kind),
            TreeKind::DefaultsHeader => {}
        }
    }

    fn toggle_profile_source(&mut self, source: BuiltinSource) {
        let mut config = self.config.clone();
        let show = !config.builtin_profiles.show || !source.enabled(&config.builtin_profiles);
        if show { self.reveal_profile_source(&mut config, source); }
        else { source.set_enabled(&mut config.builtin_profiles, false); }
        self.persist_profiles(config);
    }

    fn reveal_profile_source(&mut self, config: &mut Config, source: BuiltinSource) {
        if config.read_only() { return; }
        let builtin = &mut config.builtin_profiles;
        if !builtin.show {
            self.toast(t("Built-in profiles are enabled again").into(), crate::app::TOAST);
        } else if !source.enabled(builtin) {
            self.toast(tf("Showing profiles from {source}", &[("source", source.label())]), crate::app::TOAST);
        }
        builtin.show = true;
        source.set_enabled(builtin, true);
    }

    fn persist_profiles(&mut self, config: Config) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        self.set_config(config);
        self.push_save_config();
        self.reveal_selected();
    }

    fn confirm_profile_delete(&mut self, id: String, notice: String) -> bool {
        let Some(page) = &mut self.settings else { return false };
        if page.deleting.take().as_ref() == Some(&id) {
            page.notice = None;
            true
        } else {
            page.deleting = Some(id);
            page.notice = Some(notice);
            false
        }
    }

    pub(crate) fn profile_tree_click(&mut self, item: usize, row: Rect, x: f32, y: f32) {
        let action = row_action(row, self.ui()).contains(x, y) && self.settings.as_ref().is_some_and(|page| match page.tree_at(item).map(|r| &r.kind) {
            Some(TreeKind::Header(header @ Header::Group(_))) => header.group_index(&page.groups).is_some(),
            Some(TreeKind::Profile(_) | TreeKind::Header(Header::Source(_))) => true,
            _ => false,
        });
        self.activate_tree(item, action);
    }

    pub(crate) fn toggle_profile_hidden(&mut self, id: &str) {
        let Some(row) = self.settings.as_ref().and_then(|p| p.profiles.iter().find(|r| r.id == id)) else { return };
        let mut config = self.config.clone();
        match row.source {
            Some(source) if row.hidden => {
                config.hidden_profiles.retain(|entry| entry != id);
                self.reveal_profile_source(&mut config, source);
            }
            Some(_) => config.hidden_profiles.push(id.to_owned()),
            None => {
                let Some(profile) = config.profiles.iter_mut().find(|p| p.id == id) else { return };
                profile.hidden = !row.hidden;
            }
        }
        let before = self.settings_row_tops();
        self.persist_profiles(config);
        self.slide_settings_rows(before);
    }

    pub(crate) fn profile_tree_key(&mut self, key: Key, mods: Mods) -> bool {
        let Some(page) = &mut self.settings else { return false };
        let Some(item) = page.current_item() else { return false };
        let Some(kind) = page.tree_at(item).map(|r| r.kind.clone()) else { return false };
        if key != Key::Delete { page.deleting = None; }
        match (key, kind) {
            (Key::Enter, TreeKind::Profile(i)) if mods.ctrl => {
                let mut config = self.config.clone();
                config.terminal.profile.clone_from(&page.profiles[i].id);
                self.persist_profiles(config);
            }
            (Key::Char('H'), TreeKind::Profile(i)) if mods == Mods::NONE => {
                let row = &page.profiles[i];
                self.swallow_chord = Some(key);
                if !row.hidden && !row.default { page.show_hidden_profiles = true; }
                let id = row.id.clone();
                self.toggle_profile_hidden(&id);
            }
            (Key::Char('H'), TreeKind::Header(Header::Source(source))) if mods == Mods::NONE => {
                self.swallow_chord = Some(key);
                self.toggle_profile_source(source);
            }
            (Key::Char('E'), TreeKind::Header(Header::Group(_))) if mods == Mods::NONE => {
                self.swallow_chord = Some(key);
                self.activate_tree(item, true);
            }
            (Key::F(5), TreeKind::Profile(_)) => self.activate_tree(item, true),
            (Key::Enter, _) => self.activate_tree(item, false),
            (Key::Delete, TreeKind::Profile(i)) => {
                let row = page.profiles[i].clone();
                if row.source.is_some() {
                    page.notice = Some(t("Detected profiles cannot be deleted; copy one with Enter instead").into());
                } else if self.confirm_profile_delete(format!("profile/{}", row.id), tf("Press Del again to delete {name}", &[("name", &row.name)])) {
                    let mut config = self.config.clone();
                    if crate::picker::explicit_default(&self.profiles, &config.terminal.profile).is_some_and(|p| p.id == row.id) {
                        config.terminal.profile.clear();
                    }
                    config.profiles.retain(|p| p.id != row.id);
                    self.persist_profiles(config);
                }
            }
            (Key::Delete, TreeKind::Header(h)) => {
                if let Some(i) = h.group_index(&page.groups) {
                    let name = page.groups[i].name.clone();
                    if self.confirm_profile_delete(format!("group/{name}"), tf("Press Del again to delete {name}", &[("name", &name)])) {
                        let mut config = self.config.clone();
                        delete_group(&mut config, i);
                        self.persist_profiles(config);
                    }
                }
            }
            (Key::Delete, TreeKind::Defaults(kind)) => self.reset_defaults(kind),
            _ => return false,
        }
        true
    }


    pub(super) fn reset_defaults(&mut self, kind: ProfileKind) {
        if !self.confirm_profile_delete(format!("defaults/{}", kind.key()), tf("Press Del again to reset {type} defaults", &[("type", kind.label())])) { return; }
        if let Some(group) = self.settings.as_mut().and_then(|p| p.group_editor.as_mut()) {
            group.defaults.remove(kind.key());
        } else {
            let mut config = self.config.clone();
            config.profile_defaults.remove(kind.key());
            if !config.keeps_profile_defaults() {
                return self.toast(inherited_defaults(), crate::app::TOAST);
            }
            self.persist_profiles(config);
        }
    }

    pub(crate) fn edit_environment(&mut self) {
        if self.settings.is_none() {
            self.open_settings();
        }
        if let Some(page) = &mut self.settings {
            page.editor = Some(ProfileEditor::global_environment(&self.config.terminal.environment));
            page.group_editor = None;
            page.defaults_kind = None;
            page.notice = None;
            self.dirty = true;
        }
    }

    fn close_profile_modal(&mut self) {
        let Some(page) = &mut self.settings else { return };
        if page.editor.take().is_none() { page.group_editor = None; }
        page.defaults_kind = None;
        page.notice = None;
        page.deleting = None;
        self.vault_input_id = self.vault_input_id.wrapping_add(1);
        self.ssh_editor_request = self.ssh_editor_request.wrapping_add(1);
    }

    fn save_profile_modal(&mut self) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        let Some(page) = self.settings.as_mut() else { return };
        let mut config = self.config.clone();
        if let Some(editor) = &mut page.editor {
            if editor.is_global_environment() {
                match editor.environment() {
                    Ok(env) => config.terminal.environment = env,
                    Err(error) => { editor.error = Some(error); return; }
                }
                self.close_profile_modal();
                self.persist_profiles(config);
                return;
            }
            if let Some(kind) = page.defaults_kind {
                let defaults = match editor.defaults_result() {
                    Ok(defaults) => defaults,
                    Err(error) => { editor.error = Some(error); return; }
                };
                if page.group_editor.is_none() {
                    config.profile_defaults.insert(kind.key().into(), defaults.clone());
                    if !config.keeps_profile_defaults() { editor.error = Some(inherited_defaults()); return; }
                }
                page.editor = None;
                page.defaults_kind = None;
                if let Some(group) = &mut page.group_editor { group.defaults.insert(kind.key().into(), defaults); return; }
            } else {
                let mut profile = match editor.profile_result() {
                    Ok(p) => p,
                    Err(error) => { editor.error = Some(error); return; }
                };
                let id = if let Some(id) = editor.original.clone() {
                    let Some(current) = editor.replacement(&mut config.profiles) else {
                        editor.error = Some(t("Profile changed or was deleted. Reopen it before saving.").into());
                        return;
                    };
                    if crate::picker::explicit_default(&self.profiles, &config.terminal.profile).is_some_and(|p| p.id == id && p.name != profile.name) {
                        config.terminal.profile.clone_from(&id);
                    }
                    profile.id.clone_from(&id);
                    *current = profile;
                    id
                } else {
                    let id = self.custom_profile_id(&profile.name);
                    profile.id.clone_from(&id);
                    config.profiles.push(profile);
                    id
                };
                self.close_profile_modal();
                self.persist_profiles(config);
                if let Some(page) = &mut self.settings {
                    if super::reveal_profile(&id, &page.groups, &page.profiles, &mut page.collapsed) {
                        self.profile_collapsed.clone_from(&page.collapsed);
                        page.refilter();
                    }
                    page.select_profile_id(&id);
                }
                self.reveal_selected();
                return;
            }
        } else if let Some(group) = &mut page.group_editor {
            match group.save(&mut config) {
                Ok(i) => {
                    let key = super::group_key(&config.groups[i]).to_owned();
                    self.close_profile_modal();
                    self.persist_profiles(config);
                    if let Some(page) = &mut self.settings { page.select_tree(&TreeKind::Header(Header::Group(key))); }
                    self.reveal_selected();
                    return;
                }
                Err(error) => { group.error = error; return; }
            }
        }
        self.persist_profiles(config);
    }

    fn step_profile_choice(&mut self, delta: isize) {
        let visible = self.settings_geometry().and_then(|geo| {
            let page = self.settings.as_ref()?;
            let (focus, menu) = page.profile_choice()?;
            let s = self.ui();
            Some(page.profile_layout(geo.page, s)?.choice_rows(s, focus, menu).len().max(1))
        }).unwrap_or(1);
        if let Some(menu) = self.settings.as_mut().and_then(SettingsPage::profile_choice_slot).and_then(Option::as_mut) {
            menu.step(delta, visible);
        }
        self.dirty = true;
    }

    fn accept_profile_choice(&mut self, index: usize) {
        let Some(page) = self.settings.as_mut() else { return };
        let Some(menu) = page.profile_choice_slot().and_then(Option::take) else { return };
        let Some((value, _)) = menu.options.into_iter().nth(index) else { return };
        if let Some(editor) = &mut page.editor {
            editor.accept_choice(value);
        } else if let Some(group) = &mut page.group_editor {
            group.fields[1] = value;
            group.error.clear();
        }
    }

    pub(crate) fn profile_modal_key(&mut self, key: Key, mods: Mods) {
        let save = mods.ctrl && matches!(key, Key::Enter | Key::Char('S'));
        if let Some(index) = self.settings.as_ref().and_then(SettingsPage::profile_choice).map(|(_, menu)| menu.index) {
            if save || matches!(key, Key::Escape | Key::Tab) {
                if let Some(choice) = self.settings.as_mut().and_then(SettingsPage::profile_choice_slot) {
                    *choice = None;
                }
                if key == Key::Escape { return; }
            } else {
                return match key {
                    Key::Enter => self.accept_profile_choice(index),
                    Key::Up => self.step_profile_choice(-1),
                    Key::Down => self.step_profile_choice(1),
                    Key::PageUp => self.step_profile_choice(-8),
                    Key::PageDown => self.step_profile_choice(8),
                    Key::Home => self.step_profile_choice(isize::MIN),
                    Key::End => self.step_profile_choice(isize::MAX),
                    _ => {}
                };
            }
        }
        if key == Key::Escape { return self.close_profile_modal(); }
        if save { return self.save_profile_modal(); }
        if mods.ctrl && key == Key::Char('V') {
            if self.settings.as_ref().and_then(|p| p.editor.as_ref()).is_some_and(ProfileEditor::password_focused) {
                self.vault_input_id = self.vault_input_id.wrapping_add(1);
                return self.push(Effect::RequestVaultPaste(self.vault_input_id));
            }
            return self.request_paste();
        }
        self.vault_input_id = self.vault_input_id.wrapping_add(1);
        let Some(page) = &mut self.settings else { return };
        if key != Key::Delete { page.deleting = None; page.notice = None; }
        let open_choice = |editable: bool| (mods == Mods::NONE && (key == Key::Enter || key == Key::Space && !editable)) || key == Key::Down && mods.alt;
        if let Some(editor) = &mut page.editor {
            if matches!(key, Key::Enter | Key::Space) {
                if let Some(action) = editor.ssh_action(key == Key::Enter) { return self.ssh_editor_action(action); }
                if editor.focuses_icon() { return self.open_overlay(OverlayKind::ProfileIcons); }
            }
            let field = editor.focused_field();
            if field.has_dropdown() && open_choice(field.editable) && !(key == Key::Enter && field.in_login_step()) {
                return editor.open_choice();
            }
            editor.key(key, mods);
            return;
        }
        let Some(group) = &mut page.group_editor else { return };
        if group.focus == 1 && open_choice(false) {
            group.open_parent_choice(&page.groups);
            return;
        }
        match key {
            Key::Tab if mods.shift => group.focus = (group.focus + 7) % 8,
            Key::Tab => group.focus = (group.focus + 1) % 8,
            Key::Up => group.focus = group.focus.saturating_sub(1),
            Key::Down => group.focus = (group.focus + 1).min(7),
            Key::Enter if group.focus >= 4 => { let kind = ProfileKind::WITH_DEFAULTS[group.focus - 4]; self.open_defaults(kind); }
            Key::Delete if group.focus >= 4 => { let kind = ProfileKind::WITH_DEFAULTS[group.focus - 4]; self.reset_defaults(kind); }
            Key::Left | Key::Right if group.focus == 1 => {
                group.cycle_parent(&page.groups, if key == Key::Left { -1 } else { 1 });
            }
            Key::Enter => group.focus = (group.focus + 1).min(7),
            Key::Backspace if matches!(group.focus, 0 | 2 | 3) => {
                if mods.ctrl { group.fields[group.focus].clear(); } else { group.fields[group.focus].pop(); }
                group.error.clear();
            }
            _ => {}
        }
    }

    pub(crate) fn profile_modal_click(&mut self, area: Rect, x: f32, y: f32) -> bool {
        let s = self.ui();
        let Some(page) = &mut self.settings else { return false };
        let Some(layout) = page.profile_layout(area, s) else { return false };
        if let Some((focus, menu)) = page.profile_choice() {
            if let Some((index, _)) = layout.choice_rows(s, focus, menu).into_iter().find(|(_, row)| row.contains(x, y)) {
                self.accept_profile_choice(index);
            } else if let Some(choice) = page.profile_choice_slot() {
                *choice = None;
            }
            return true;
        }
        page.notice = None;
        page.deleting = None;
        self.vault_input_id = self.vault_input_id.wrapping_add(1);
        match layout.hit(x, y) {
            Some(EditorHit::Cancel) => self.close_profile_modal(),
            Some(EditorHit::Save) => self.save_profile_modal(),
            Some(EditorHit::Tab(i)) => { if let Some(e) = &mut page.editor { e.select_tab(i); } }
            Some(EditorHit::Field(i)) => {
                if let Some(e) = &mut page.editor {
                    e.focus = i;
                    if let Some(action) = e.ssh_action(false) { self.ssh_editor_action(action); }
                    else if e.focuses_icon() { self.open_overlay(OverlayKind::ProfileIcons); }
                    else if e.focused_field().has_dropdown() {
                        let arrow = layout.fields.iter().find(|(index, _)| *index == i).is_some_and(|(_, slot)| choice_trigger(field_control(*slot, s), s).contains(x, y));
                        if arrow || !e.focused_field().editable { e.open_choice(); }
                    } else { e.activate(i); }
                } else if let Some(g) = &mut page.group_editor {
                    g.focus = i;
                    if i == 1 { g.open_parent_choice(&page.groups); }
                    if i >= 4 { self.open_defaults(ProfileKind::WITH_DEFAULTS[i - 4]); }
                }
            }
            None => {}
        }
        true
    }

    pub(crate) fn profile_modal_wheel(&mut self, dy: f32) -> bool {
        if self.settings.as_ref().and_then(SettingsPage::profile_choice).is_some() {
            self.step_profile_choice(-(dy.signum() as isize) * 3);
            return true;
        }
        let Some(page) = &mut self.settings else { return false };
        let (focus, count) = if let Some(e) = &mut page.editor {
            (&mut e.focus, e.tabs[e.tab].fields.len())
        } else if let Some(g) = &mut page.group_editor { (&mut g.focus, 8) } else { return false };
        *focus = (*focus as isize - dy.signum() as isize).clamp(0, count.saturating_sub(1) as isize) as usize;
        self.vault_input_id = self.vault_input_id.wrapping_add(1);
        self.dirty = true;
        true
    }
}
