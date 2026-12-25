use crate::input::{Key, Mods};
use crate::keymap::Action;
use crate::overlay::{Overlay, OverlayKind, Pick};
use crate::panes::{PaneId, Side};
use super::{SETTINGS_PANE, TAB_COLORS, SerialControl, Effect, App};

impl App {
    pub(crate) fn prompt_pending_serial(&mut self) {
        let focus = self.focused_pane();
        let settings = focus == Some(SETTINGS_PANE);
        if let Some(OverlayKind::SerialSpeed(pane) | OverlayKind::SerialPort(pane)) = self.overlay.as_ref().map(|o| o.kind) {
            if (focus != Some(pane) && !(settings && self.background_launches.contains(&pane))) || self.panes.get(&pane).is_none_or(|p| p.exited.is_some()) {
                self.overlay = None;
            } else {
                return;
            }
        }
        let pending = focus.into_iter().chain(self.background_launches.iter().copied().filter(|_| settings)).find_map(|id| {
            let launch = self.panes.get(&id)?.pending.as_ref()?;
            if launch.needs_port() { return Some(OverlayKind::SerialPort(id)); }
            launch.baud_placeholder().map(|_| OverlayKind::SerialSpeed(id))
        });
        let Some(kind) = pending else { return };
        let direct = self.asked_directly();
        if !self.claim_prompt() { return; }
        self.open_overlay(kind);
        if !direct { self.guard_prompt(crate::pointer::Owner::Overlay); }
    }

    pub fn serial_ports_ready(&mut self, pane: PaneId, ports: Vec<(String, String)>) {
        let kind = OverlayKind::SerialPort(pane);
        if self.overlay.as_ref().is_none_or(|o| o.kind != kind) { return; }
        if let [(port, _)] = ports.as_slice() {
            self.overlay = None;
            self.choose_serial_port(pane, port);
        } else {
            let mut items: Vec<_> = ports.into_iter().map(|(value, hint)| Pick { label: value.clone(), value, hint, ..Pick::default() }).collect();
            if items.is_empty() {
                items.push(Pick { label: crate::i18n::t("No serial ports found. Scan again").into(), ..Pick::default() });
            }
            self.overlay = Some(Overlay::new(kind, items).opened(self.clock()));
        }
        self.dirty = true;
    }

    fn choose_serial_port(&mut self, pane: PaneId, port: &str) {
        let Some(launch) = self.panes.get_mut(&pane).and_then(|p| p.pending.as_mut()).filter(|l| l.needs_port()) else { return };
        if let Some(spec) = launch.serial.as_mut() {
            *spec = format!("{port}{}", spec.trim_start());
        }
    }

    fn refresh_containers(&mut self) {
        if self.config.builtin_profiles.show && self.config.builtin_profiles.containers {
            self.effects.push(Effect::RefreshContainers);
        }
    }

    pub(super) fn open_filtered_profiles(&mut self, filter: crate::picker::ProfileFilter<'_>) {
        if matches!(filter, crate::picker::ProfileFilter::Section(crate::picker::ProfileSection::Containers | crate::picker::ProfileSection::Local)) {
            self.refresh_containers();
        }
        self.reset_shortcut();
        let mut overlay = Overlay::new(OverlayKind::Profiles, self.filtered_profile_picks(filter));
        if let crate::picker::ProfileFilter::Section(section) = filter { overlay.profile_section = Some(section); }
        if let crate::picker::ProfileFilter::Group(group) = filter { overlay.profile_group = Some(group.to_owned()); }
        self.overlay = Some(overlay.with_quick_connect(None, self.quick_ssh().is_some()).opened(self.clock()));
        self.dirty = true;
    }

    pub(crate) fn open_overlay(&mut self, kind: OverlayKind) {
        self.cancel_scheme_preview();
        if kind.is_profile_picker() || kind == OverlayKind::WorkspaceProfile { self.refresh_containers(); }
        self.reset_shortcut();
        self.cancel_quick_selection();
        if !kind.searches_output() {
            self.session_search = Default::default();
        }
        self.list_motion.overlay = Default::default();
        let mut history_seq = 0;
        let items = match kind {
            OverlayKind::Commands => self.command_picks(),
            OverlayKind::Sessions => self.session_manager_rows(),
            OverlayKind::CrashRecovery | OverlayKind::CrashReport => self.crash_picks(kind == OverlayKind::CrashRecovery),
            OverlayKind::HttpsConflict => self.https_conflict_choices(),
            OverlayKind::ExtensionPermissions | OverlayKind::PaneWindows(_) | OverlayKind::SessionActions | OverlayKind::KillSession | OverlayKind::OpenGroup => Vec::new(),
            OverlayKind::Tabs => self.tab_picks().into_iter().chain(self.closed_tab_picks()).collect(),
            OverlayKind::FindFile(_) | OverlayKind::SessionSearch | OverlayKind::CommandOutput(..) => Vec::new(),
            OverlayKind::CommandHistory(pane) => {
                let (seq, items) = self.command_history_picks(pane);
                history_seq = seq;
                items
            }
            OverlayKind::Matches(pane) => self.matched_picks(pane),
            OverlayKind::SavedCommands(_) => Vec::new(),
            OverlayKind::EnvSets(pane) => self.env_picks(pane),
            OverlayKind::TypeSecret(_) => self.secret_picks(),
            OverlayKind::Workspaces | OverlayKind::DeleteWorkspace => self.workspace_picks(),
            OverlayKind::WorkspaceName { .. } | OverlayKind::AllWindowsSnapshotName | OverlayKind::SnapshotName | OverlayKind::SnippetName | OverlayKind::TransferCollision(_) | OverlayKind::MacroConfirm | OverlayKind::RenameSnippet | OverlayKind::DeleteSnippet | OverlayKind::Parameters | OverlayKind::ImportSchemes | OverlayKind::TerminalImport(_) => Vec::new(),
            OverlayKind::Profiles => self.profile_picks(),
            OverlayKind::TabProfiles => self.filtered_profile_picks(crate::picker::ProfileFilter::TabMenu),
            OverlayKind::PaneProfile(_) => self.filtered_profile_picks(crate::picker::ProfileFilter::SinglePane),
            OverlayKind::ProfileCreate => crate::profiles_page::profile_creation(),
            OverlayKind::ProfileTemplates => crate::profiles_page::profile_templates(),
            OverlayKind::ProfileIcons => crate::profiles_page::profile_icons(),
            OverlayKind::Schemes => self.available_schemes().map(|(s, _, source)| Pick {
                label: s.name.clone(), value: s.name, hint: source.unwrap_or_default().into(), ..Pick::default()
            }).collect(),
            OverlayKind::WorkspaceProfile => self.workspace_profile_picks(),
            OverlayKind::WorkspaceColor | OverlayKind::TabColors => TAB_COLORS.iter().map(|(name, hex)| Pick { label: crate::i18n::t(name).to_owned(), hint: hex.to_string(), value: hex.to_string(), ..Pick::default() }).collect(),
            OverlayKind::SerialPort(pane) => {
                self.effects.push(Effect::ListSerialPorts(pane));
                Vec::new()
            }
            OverlayKind::SerialSpeed(pane) => {
                self.overlay = Some(Overlay::serial_speed(pane).opened(self.clock()));
                self.dirty = true;
                return;
            }
            OverlayKind::SshKeys(_) => Vec::new(),
            OverlayKind::SshPorts(pane) => self.ssh_forward_picks(pane),
        };
        let mut overlay = Overlay::new(kind, items);
        overlay.history_seq = history_seq;
        if kind == OverlayKind::Profiles {
            overlay = overlay.with_quick_connect(Some(self.config.picker.quick_connect), self.quick_ssh().is_some());
        }
        if kind == OverlayKind::Commands { overlay = overlay.with_settings_search(); }
        if kind == OverlayKind::Schemes {
            let current = self.current_scheme();
            if let Some(at) = overlay.shown.iter().position(|(i, _)| overlay.items[*i].value.eq_ignore_ascii_case(current)) {
                overlay.select(at);
            }
            self.scheme_preview = Some((self.active_scheme_tab(), current.to_owned()));
        }
        self.overlay = Some(overlay.opened(self.clock()));
        if kind == OverlayKind::Commands { self.request_project_palette(); }
        if matches!(kind, OverlayKind::Commands | OverlayKind::Tabs) {
            self.start_tab_pick_probe();
        }
        self.dirty = true;
    }

    #[cfg(test)]
    pub(crate) fn choose(&mut self, kind: OverlayKind, value: String) {
        let action = self.overlay.as_ref().and_then(|o| o.items.iter().find(|p| p.value == value)).map(|p| p.action.clone()).unwrap_or_default();
        self.choose_row(kind, value, action);
    }

    pub(crate) fn choose_row(&mut self, kind: OverlayKind, value: String, action: crate::overlay::PickAction) {
        use crate::overlay::PickAction;
        match action {
            PickAction::OpenSnapshot(target) => return self.choose_snapshot(target, false),
            PickAction::ForgetSnapshot(target) => return self.choose_snapshot(target, true),
            PickAction::Macro(target) => return self.choose_macro(target),
            PickAction::Environment(target) => {
                if let OverlayKind::EnvSets(pane) = kind { self.apply_env_set(pane, target); }
                return;
            }
            PickAction::Profile(role) => return self.choose_profile_row(kind, role, &value),
            PickAction::SearchSettings => return self.search_settings(value),
            PickAction::Value => {}
        }
        if let OverlayKind::FindFile(pane) = kind { return self.choose_file_hit(pane, &value, false); }
        if let OverlayKind::SavedCommands(pane) = kind { return self.choose_saved_command(pane, &value, false, false); }
        if let OverlayKind::SshPorts(pane) = kind {
            return self.choose_ssh_forward(pane, &value);
        }
        if kind.searches_output() {
            self.choose_session_match(&value);
            return;
        }
        if self.overlay.as_ref().is_some_and(|o| o.workspace_target.is_some()) {
            return self.submit_workspace_edit(kind, &value);
        }
        if let OverlayKind::WorkspaceName { rename } = kind {
            return self.submit_workspace_name(rename, &value);
        }
        if kind == OverlayKind::Sessions && value.is_empty() { return; }
        if kind == OverlayKind::Commands && self.choose_project_command(&value) { return; }
        if matches!(kind, OverlayKind::RenameSnippet | OverlayKind::DeleteSnippet) { return self.submit_snippet_change(kind, &value); }
        if let OverlayKind::TransferCollision(id) = kind { return self.choose_transfer_conflict(id, &value); }
        if kind == OverlayKind::ExtensionPermissions {
            if let Some(grant) = self.overlay.take().and_then(|o| o.extension_grant) { self.push(Effect::Extension(crate::extensions::Request::Permissions(grant, value == "allow"))); }
            self.dirty = true;
            return;
        }
        if kind == OverlayKind::OpenGroup {
            let ids = self.overlay.take().unwrap().group_members;
            self.dirty = true;
            if value == "open" { self.launch_group(ids); }
            return;
        }
        if kind == OverlayKind::MacroConfirm { return self.answer_macro(value == "Yes"); }
        if kind == OverlayKind::Parameters { return self.focus_parameter(value.parse().ok(), false); }
        if kind == OverlayKind::SnippetName {
            return self.submit_snippet_name(&value);
        }
        if let OverlayKind::TypeSecret(pane) = kind {
            return self.choose_type_secret(pane, &value, false);
        }
        if matches!(kind, OverlayKind::TerminalImport(_)) { return self.choose_terminal_import(&value); }
        if kind == OverlayKind::ImportSchemes {
            return self.choose_import(&value);
        }
        if kind == OverlayKind::AllWindowsSnapshotName {
            let name = value.trim();
            if name.is_empty() { return; }
            if self.config.read_only() { return self.warn_read_only_config(); }
            self.overlay = None;
            self.push(Effect::SaveAllWindowsSnapshot(name.to_owned()));
            return;
        }
        if kind == OverlayKind::SnapshotName {
            return self.save_snapshot(&value);
        }
        self.overlay = None;
        self.dirty = true;
        match kind {
            OverlayKind::OpenGroup | OverlayKind::ExtensionPermissions | OverlayKind::WorkspaceProfile | OverlayKind::WorkspaceColor | OverlayKind::FindFile(_) | OverlayKind::TypeSecret(_) | OverlayKind::EnvSets(_) | OverlayKind::SavedCommands(_) => {}
            OverlayKind::ProfileCreate => self.create_profile_item(&value),
            OverlayKind::ProfileTemplates => self.edit_profile_template(&value),
            OverlayKind::SshKeys(_) => self.choose_ssh_key(value),
            OverlayKind::SshPorts(_) => {}
            OverlayKind::SessionSearch | OverlayKind::CommandOutput(..) | OverlayKind::WorkspaceName { .. } | OverlayKind::AllWindowsSnapshotName | OverlayKind::SnapshotName | OverlayKind::SnippetName | OverlayKind::TransferCollision(_) | OverlayKind::MacroConfirm | OverlayKind::RenameSnippet | OverlayKind::DeleteSnippet | OverlayKind::Parameters | OverlayKind::ImportSchemes | OverlayKind::TerminalImport(_) => {}
            OverlayKind::CommandHistory(pane) => self.search_command_output(pane, &value),
            OverlayKind::Matches(pane) => self.reveal_collected(pane, &value),
            OverlayKind::Workspaces => self.choose_workspace(&value),
            OverlayKind::DeleteWorkspace => self.request_workspace_delete(&value),
            OverlayKind::PaneWindows(pane) => {
                let target = if value == "new" { None } else if let Ok(id) = value.parse() { Some(id) } else { return };
                self.push(Effect::MovePaneWindow { pane, target, point: None });
            }
            OverlayKind::Sessions => self.choose_managed_session(&value),
            OverlayKind::HttpsConflict => self.resolve_https_conflict(&value),
            OverlayKind::CrashRecovery | OverlayKind::CrashReport => self.choose_crash_action(&value),
            OverlayKind::SessionActions | OverlayKind::KillSession => self.managed_session_action(&value),
            OverlayKind::ProfileIcons => self.set_profile_icon(value),
            OverlayKind::SerialPort(pane) => {
                self.choose_serial_port(pane, &value);
                self.prompt_pending_serial();
            }
            OverlayKind::SerialSpeed(pane) => {
                let Ok(baud) = value.parse() else { return };
                if let Some(launch) = self.panes.get_mut(&pane).and_then(|p| p.pending.as_mut()) {
                    if let (Some(at), Some(spec)) = (launch.baud_placeholder(), launch.serial.as_mut()) {
                        spec.replace_range(at..at + 1, &value);
                    }
                } else if self.serial_pane() == Some(pane) {
                    self.effects.push(Effect::SerialControl { pane, control: SerialControl::Baud(baud) });
                }
            }
            OverlayKind::Tabs => {
                self.choose_tab_pick(&value);
            }
            OverlayKind::Commands => {
                if self.choose_tab_pick(&value) || self.choose_snippet(&value, false) {
                    return;
                }
                if let Some(a) = Action::from_id(&value) {
                    self.run(a);
                }
            }
            OverlayKind::Profiles | OverlayKind::TabProfiles | OverlayKind::PaneProfile(_) => {}
            OverlayKind::TabColors => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.color = (!value.is_empty()).then_some(value);
                }
            }
            OverlayKind::Schemes => self.apply_scheme(value),
        }
    }

    pub(crate) fn close_overlay(&mut self) {
        if self.overlay.as_ref().is_some_and(|o| o.kind == OverlayKind::CrashRecovery) { return self.choose_crash_action("no"); }
        if self.overlay.as_ref().is_some_and(|o| matches!(o.kind, OverlayKind::SessionActions | OverlayKind::KillSession)) { return self.open_overlay(OverlayKind::Sessions); }
        if let Some(OverlayKind::TransferCollision(id)) = self.overlay.as_ref().map(|o| o.kind) { return self.choose_transfer_conflict(id, "cancel"); }
        if self.overlay.as_ref().is_some_and(|o| o.kind == OverlayKind::MacroConfirm) { return self.answer_macro(false); }
        self.session_search = Default::default();
        if let Some(OverlayKind::SerialSpeed(pane) | OverlayKind::SerialPort(pane)) = self.overlay.take().map(|o| o.kind) {
            if self.panes.get(&pane).is_some_and(|p| p.pending.is_some()) {
                self.close_pane(pane);
            }
        }
        self.cancel_scheme_preview();
        self.dirty = true;
    }

    pub(crate) fn overlay_key(&mut self, key: Key, mods: Mods) {
        if self.scroll_overlay_key(key) {
            return self.preview_scheme();
        }
        let Some(o) = self.overlay.as_mut() else { return };
        self.dirty = true;
        match key {
            Key::Escape => return self.close_overlay(),
            Key::Char(c @ ('V' | 'C')) if mods.alt && !mods.ctrl && matches!(o.kind, OverlayKind::CommandOutput(..)) => {
                self.swallow_chord = Some(key);
                self.toggle_output_filter(c == 'V');
            }
            Key::Tab | Key::Up | Key::Down if o.kind == OverlayKind::Parameters => self.focus_parameter(None, key == Key::Up || (key == Key::Tab && mods.shift)),
            Key::Enter if o.kind == OverlayKind::Parameters => self.submit_parameters(),
            Key::Delete if matches!(o.kind, OverlayKind::Workspaces | OverlayKind::DeleteWorkspace) => {
                if let Some(value) = o.selected_value() { self.request_workspace_delete(&value); }
            }
            Key::Char('C') if mods.ctrl && !mods.alt && !mods.meta && matches!(o.kind, OverlayKind::CommandHistory(_) | OverlayKind::CommandOutput(..)) => {
                self.swallow_chord = Some(key);
                let kind = o.kind;
                if let Some(value) = o.selected_value() {
                    if let OverlayKind::CommandHistory(pane) = kind {
                        self.copy_command_from_history(pane, &value);
                    } else if self.choose_session_match(&value) {
                        self.copy();
                    }
                }
            }
            Key::Char(c @ ('B' | 'E' | 'O')) if mods.ctrl && !mods.alt && !mods.meta && matches!(o.kind, OverlayKind::CommandHistory(_)) => {
                self.swallow_chord = Some(key);
                let kind = o.kind;
                if let (OverlayKind::CommandHistory(pane), Some(value)) = (kind, o.selected_value()) {
                    match c {
                        'B' => self.toggle_command_bookmark(pane, &value),
                        'E' => self.export_command_markdown(pane, &value),
                        _ if mods.shift => self.open_command_view(pane, &value, true),
                            _ => self.open_command_in_tab(pane, &value),
                    }
                }
            }
            Key::Up => o.step(-1),
            Key::Down => o.step(1),
            Key::PageUp => o.step(-8),
            Key::PageDown => o.step(8),
            Key::Backspace if o.kind == OverlayKind::Profiles && o.query_text().is_empty() => {
                let provider = o.quick_provider();
                let id = o.selected_pick().and_then(Pick::profile_id).map(str::to_owned);
                let address = id.and_then(|id| self.profile_edit_address(&id, provider));
                if let (Some(address), Some(o)) = (address, self.overlay.as_mut()) {
                    o.set_query(&address);
                }
            }
            Key::Backspace => {
                o.backspace(mods.ctrl);
                self.session_search_edited();
            }
            Key::Enter if mods.shift && matches!(o.kind, OverlayKind::Profiles | OverlayKind::TabProfiles) => {
                let Some(pick) = o.selected_pick() else { return };
                let crate::overlay::PickAction::Profile(role) = pick.action else { return };
                let value = pick.value.clone();
                if let Some(profile) = self.selected_profile(role, &value) {
                    self.overlay = None;
                    if self.profiles.iter().any(|p| p.id == profile.id) { self.note_recent(&profile.id); }
                    self.push(Effect::NewProfileWindow(Box::new(profile)));
                }
            }
            Key::Enter if mods.ctrl && o.kind == OverlayKind::Profiles => {
                let Some(pick) = o.selected_pick() else { return };
                let crate::overlay::PickAction::Profile(role) = pick.action else { return };
                let value = pick.value.clone();
                if let Some(p) = self.selected_profile(role, &value) {
                    self.overlay = None;
                    if self.profiles.iter().any(|entry| entry.id == p.id) { self.note_recent(&p.id); }
                    self.split_with(Side::Right, p);
                }
            }
            Key::Enter => {
                if let Some(v) = o.selected_value() {
                    let kind = o.kind;
                    if let OverlayKind::FindFile(pane) = kind { return self.choose_file_hit(pane, &v, mods.ctrl); }
                    if let OverlayKind::SavedCommands(pane) = kind { return self.choose_saved_command(pane, &v, mods.ctrl, mods.shift); }
                    if let OverlayKind::TypeSecret(pane) = kind {
                        return self.choose_type_secret(pane, &v, mods.shift);
                    }
                    if mods.shift && kind == OverlayKind::Commands && self.choose_snippet(&v, true) { return; }
                    let action = self.overlay.as_ref().and_then(Overlay::selected_pick).map(|p| p.action.clone()).unwrap_or_default();
                    self.choose_row(kind, v, action);
                }
            }
            Key::Char('V') if mods.ctrl => self.request_paste(),
            _ => {}
        }
        self.preview_scheme();
    }
}
