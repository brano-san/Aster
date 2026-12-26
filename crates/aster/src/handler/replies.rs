use super::*;

impl<P: Platform> Handler<P> {
    pub(super) fn drain_store(&mut self) {
        if self.phase.restarting() { return; }
        let mut completed = None;
        for _ in 0..128 {
            let Ok(mut event) = self.store_rx.try_recv() else { break };
            event.follow_pane(|id, pane| self.pane_owner(id, pane));
            match event {
                StoreEvent::PaneSearch(id, job, update) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.pane_search_update(job, update); }
                }
                StoreEvent::SessionSearch(id, reply) => {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.session_search_reply(reply);
                    }
                }
                StoreEvent::WorkspaceRoot(id, pane, dir, root) => self.workspace_root_found(id, pane, dir, root),
                StoreEvent::EnvSet(id, pane, generation, prepared) => self.environment_prepared(id, pane, generation, prepared),
                StoreEvent::LayoutWorktree(id, work, result) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.layout_worktree_ready(*work, result); }
                }
                StoreEvent::Executable(id, pane, generation, seq, name) => {
                    self.tasks.suggestions.finish(pane, seq);
                    self.start_suggestion();
                    if let Some(state) = self.windows.get_mut(&id) { state.app.executable_found(pane, generation, seq, name); }
                }
                StoreEvent::GitStatus(id, pane, request, info) => self.git_status_ready(id, pane, request, info),
                StoreEvent::TerminalImport(id, request, reply) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.terminal_import_ready(request, reply); }
                }
                StoreEvent::SchemeFiles(id, files) => {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.import_scheme_files(files);
                    }
                }
                StoreEvent::DebugViewer(id, result) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.debug_view_ready(result); }
                }
                StoreEvent::OutputPathError(id) => {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.output_path_failed();
                    }
                }
                StoreEvent::EditRefused(id) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.edit_refused(); }
                }
                StoreEvent::Exported(id, name, result) => self.export_finished(id, name, result),
                StoreEvent::Extensions(crate::extensions::Event::Snapshot(snapshot)) => self.extensions_changed(snapshot),
                StoreEvent::Extensions(crate::extensions::Event::Actions { extension, source }) => {
                    self.extension_actions.push(extension, source);
                }
                StoreEvent::Extensions(crate::extensions::Event::CommandFailed(window, error)) => {
                    if let Some(state) = self.windows.get_mut(&window) {
                        state.app.extension_action(aster_core::extensions::Action::Notify(error.message()));
                    }
                }
                StoreEvent::Extensions(crate::extensions::Event::Reply(window, reply)) => {
                    if let Some(state) = self.windows.get_mut(&window) {
                        state.app.extension_reply(reply);
                    }
                }
                StoreEvent::Sync(event) => self.sync_event(event),
                StoreEvent::Launcher(window, result) => self.launcher_changed(window, result),
                StoreEvent::ConfigEncryption(encrypted) => self.config_encryption_changed(encrypted),
                StoreEvent::ConfigOpened(window, request, result) => self.config_opened(window, request, result),
                StoreEvent::BackgroundImage { window, revision, bitmap } => {
                    if let Some(state) = self.windows.get_mut(&window) {
                        state.app.background_image_loaded(revision, bitmap);
                    }
                }
                StoreEvent::ForegroundChildren(id, answers) => {
                    if let Some(s) = self.windows.get_mut(&id) {
                        crate::foreground_probe::deliver(Ok(answers), |batch| s.app.foreground_children_ready(batch));
                    }
                }
                StoreEvent::CommandProbe { request, busy } => {
                    self.command_routes.finish(request, &mut self.windows, |state| state.app.command_probe_finished(request, busy));
                }
                StoreEvent::VaultAccess(window, prompt) => {
                    if prompt.session.as_ref().is_some_and(|(_, cancel)| cancel.try_recv().is_err_and(|e| e.is_disconnected())) { continue; }
                    self.queue_access(window, prompt);
                }
                StoreEvent::SecretFailed(window, issue) => {
                    if let Some(state) = self.windows.get_mut(&window) { state.app.secret_request_failed(issue); }
                }
                StoreEvent::VaultReply(window, request, result) => {
                    if let Some(state) = self.windows.get_mut(&window) {
                        state.app.vault_reply(request, result);
                    }
                }
                StoreEvent::Vault(update) => self.vault_updated(update),
                StoreEvent::FontFaces(window, family, result) => self.font_faces_ready(window, family, result),
                StoreEvent::FontFamilies { monospace, all } => self.font_families_ready(monospace, all),
                StoreEvent::FileSearch(id, update) => { if let Some(state) = self.windows.get_mut(&id) { state.app.file_search_update(update); } }
                StoreEvent::StreamConnected(id, pane) => self.stream_connected(id, pane),
                StoreEvent::SerialSpeed(id, pane, baud) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.serial_speed_confirmed(pane, baud); }
                }
                StoreEvent::ProfileFiles(rows) => {
                    self.sources.files = rows;
                    self.refresh_profiles();
                }
                StoreEvent::SshProfiles(revision, rows) => {
                    if self.sources.accept(revision, rows) { self.refresh_profiles(); }
                }
                StoreEvent::Containers(rows) => {
                    self.scanning_containers = false;
                    self.sources.containers = rows;
                    self.refresh_profiles();
                }
                StoreEvent::SerialPorts(id, pane, scan, result) => self.serial_ports_ready(id, pane, scan, result),
                StoreEvent::LocalSessionInfo(id, pane, result) => {
                    if let Some(s) = self.windows.get_mut(&id) { s.app.local_session_info(pane, result); }
                }
                StoreEvent::HotkeyRefused(id, key) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.global_hotkey_refused(&key); }
                }
                StoreEvent::ClipboardFailed(id) => self.clipboard_failed(id),
                StoreEvent::TerminalClipboard(id, target, ordered, result) => self.clipboard_ready(id, target, ordered, result),
                StoreEvent::SessionLog(id, pane, serial, active, error) => self.session_log_changed(id, pane, serial, active, error),
                StoreEvent::CrashClipboard(id, result) => { if let Some(s) = self.windows.get_mut(&id) { s.app.crash_clipboard(result); } }
                StoreEvent::ManagedSessions(id, request, result) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.managed_sessions(request, result); }
                }
                StoreEvent::ConfigChanged => self.reload_config(true),
                StoreEvent::Config(revision, stamp, source, config) => self.config_read(revision, stamp, source, config),
                StoreEvent::StartMenuShortcut(window, result) => self.start_menu_shortcut_changed(window, result),
                StoreEvent::InstallationError(id, error) => {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.installation_error(&error.to_string());
                    }
                }
                StoreEvent::DefaultTerminal(window, result) => self.default_terminal_changed(window, result),
                StoreEvent::SyncToken(window, url, result) => {
                    if self.config.sync.url == url {
                        if let Some(state) = self.windows.get_mut(&window) { state.app.sync_token_saved(result); }
                    }
                }
                StoreEvent::ArchiveLine(window, pane, request, line, result) => {
                    if let Some(state) = self.windows.get_mut(&window) { state.app.archive_line(pane, request, line, result); }
                }
                StoreEvent::GitDiff(id, pane, version, result) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.git_view_ready(pane, version, result); }
                }
                StoreEvent::FileViewer(id, source, result, line, target, origin) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.file_view_from(source, result, line, target, origin); }
                }
                StoreEvent::ProjectCommands(id, request, result) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.project_commands_loaded(request, result); }
                }
                StoreEvent::History(reply) => self.history_ready(reply),
                StoreEvent::ConfigStatus(revision, error, retry) => self.config_saved(revision, error, retry),
                StoreEvent::RawConfigSaved(id, result) => self.raw_config_saved(id, result),
                StoreEvent::RestartReady(revision, _, _) if !self.restart_revision.current(revision) => continue,
                StoreEvent::RestartReady(_, id, result) => match result {
                    Ok(exe) => self.prepare_restart_session(Restart::Settings(id), exe),
                    Err(error) => self.restart_error(Restart::Settings(id), &error),
                },
                StoreEvent::Checkpoint(revision, error) => self.checkpoint_saved(revision, error),
                StoreEvent::RestartSessionSaved(revision, cause, result) => {
                    if self.restart_revision.current(revision) { completed = Some((revision, cause, result)); }
                }
                StoreEvent::DefaultConfig(window, result) => self.default_config_ready(window, result),
                StoreEvent::SshPassword(window, request, result) => {
                    if let Some(state) = self.windows.get_mut(&window) { state.app.ssh_password_updated(request, result); }
                }
                StoreEvent::SshKeys(window, request, import, result) => {
                    if let Some(state) = self.windows.get_mut(&window) { state.app.ssh_key_files(request, import, result); }
                }
                StoreEvent::SshKeyImported(window, request, result) => {
                    if let Some(state) = self.windows.get_mut(&window) { state.app.ssh_identity_imported(request, result); }
                }
                StoreEvent::Known { window, pane, key, line, known } => self.secret_checked(window, pane, key, line, known),
                StoreEvent::TypeSecret { window, pane, session, request, enter, result } => self.type_secret(window, pane, session, request, enter, result),
                StoreEvent::Fill { window, pane, session, key, request, result } => self.fill_secret(window, pane, session, key, request, result),
            }
        }
        if !self.store_rx.is_empty() { self.waker.wake(); }
        if completed.is_some_and(|(revision, cause, result)| self.complete_restart(revision, cause, result)) { return; }
        self.deliver_extension_actions();
    }

    pub(super) fn drain_updates(&mut self) {
        while let Some((job, reply)) = self.updates.receive() {
            let owner = job.owner;
            let target = self.windows.contains_key(&owner).then_some(owner).or_else(|| self.request_target());
            match reply {
                crate::update::Reply::Ui(event) => {
                    let Some(id) = target else { continue };
                    let Some(state) = self.windows.get_mut(&id) else { continue };
                    if let Some(notice) = crate::update::deliver(owner, id, &mut state.app, event) {
                        state.queued.push_back((vec![Effect::Notify(notice)], None));
                    }
                }
                crate::update::Reply::Restart(exe, _) => {
                    self.prepare_restart_session(Restart::Installed(job), exe);
                }
            }
        }
    }
}
