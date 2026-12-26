use super::*;

impl<P: Platform> Handler<P> {
    pub(super) fn drain_store(&mut self) {
        if self.restarting { return; }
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
                StoreEvent::WorkspaceRoot(id, pane, dir, root) => {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.workspace_folder_found(pane, &dir);
                        if let Some(root) = root { state.app.workspace_root_resolved(pane, &dir, &root); }
                    }
                }
                StoreEvent::EnvSet(id, pane, generation, prepared) => {
                    let Some(state) = self.windows.get_mut(&id) else { continue };
                    if !state.app.env_target(pane, generation) { state.app.env_set_failed(); continue; }
                    let events = self.store_events.clone();
                    if !self.sessions.get(&(id, pane)).zip(prepared).is_some_and(|(session, env)| session.apply_environment(env, move || events.post(StoreEvent::EnvSet(id, pane, generation, None)))) {
                        state.app.env_set_failed();
                    }
                }
                StoreEvent::LayoutWorktree(id, work, result) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.layout_worktree_ready(*work, result); }
                }
                StoreEvent::Executable(id, pane, generation, seq, name) => {
                    self.tasks.suggestions.finish(pane, seq);
                    self.start_suggestion();
                    if let Some(state) = self.windows.get_mut(&id) { state.app.executable_found(pane, generation, seq, name); }
                }
                StoreEvent::GitStatus(id, pane, request, info) => {
                    self.tasks.status.finish(pane, request);
                    self.start_status_checks();
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.set_git_status(pane, request, info);
                    }
                }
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
                StoreEvent::Exported(id, name, result) => match result {
                    Ok(path) => self.store_events.open::<P>(id, &path.to_string_lossy()),
                    Err(error) => {
                        tracing::error!("{name}: {error}");
                        if let Some(state) = self.windows.get_mut(&id) { state.app.export_failed(&name, &error); }
                    }
                },
                StoreEvent::Extensions(crate::extensions::Event::Snapshot(snapshot)) => {
                    crate::crash::active_extensions(&snapshot);
                    for state in self.windows.values_mut() {
                        state.app.set_extensions(snapshot.clone());
                    }
                    self.installed_extensions = snapshot;
                }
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
                StoreEvent::Launcher(window, result) => match result {
                    Ok(installed) => {
                        self.launcher_installed = Some(installed);
                        for state in self.windows.values_mut() {
                            state.app.set_launcher_installed(installed);
                        }
                    }
                    Err(e) => {
                        tracing::warn!("applications menu: {e}");
                        if let Some(state) = window.and_then(|id| self.windows.get_mut(&id)) {
                            state.app.launcher_error(&e.to_string());
                        }
                    }
                },
                StoreEvent::ConfigEncryption(encrypted) => {
                    if encrypted != self.config.vault.encrypt_config {
                        let mut config = self.config.clone();
                        config.vault.encrypt_config = encrypted;
                        self.apply_config(config);
                        self.reload_config(true);
                    }
                    for state in self.windows.values_mut() {
                        state.app.set_config_encrypted(encrypted);
                    }
                }
                StoreEvent::ConfigOpened(window, request, result) => {
                    if let Some(state) = self.windows.get_mut(&window).filter(|state| state.app.config_unlock_waiting(request)) {
                        match result {
                            Ok(config) => self.startup_config = Some((window, config)),
                            Err(issue) => state.app.config_unlock_error(request, issue),
                        }
                    }
                }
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
                StoreEvent::Vault(update) => {
                    if let Some(sealed) = update.sealed.filter(|sealed| sealed != &self.config.vault.sealed) {
                        let mut config = self.config.clone();
                        config.vault.sealed = sealed;
                        self.apply_config(config);
                        self.reload_config(true);
                    }
                    self.show_vault(update.view);
                }
                StoreEvent::FontFaces(window, family, result) => {
                    if let Some(state) = self.windows.get_mut(&window) {
                        match result {
                            Ok(faces) => state.app.set_font_faces(family, faces),
                            Err(error) => state.app.font_faces_failed(&family, &error),
                        }
                    }
                }
                StoreEvent::FontFamilies { monospace, all } => {
                    for state in self.windows.values_mut() {
                        state.app.set_font_families(monospace.clone(), all.clone());
                    }
                    self.font_families = Some((monospace, all));
                }
                StoreEvent::FileSearch(id, update) => { if let Some(state) = self.windows.get_mut(&id) { state.app.file_search_update(update); } }
                StoreEvent::StreamConnected(id, pane) => {
                    if let Some(session) = self.sessions.get(&(id, pane)) {
                        if session.connection.as_ref().is_some_and(crate::session::ConnectionNotice::take) {
                            if let Some(state) = self.windows.get_mut(&id) { state.app.group_result(pane, true); }
                        }
                    }
                }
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
                StoreEvent::SerialPorts(id, pane, scan, result) => {
                    if !self.scans.accept((id, pane), scan) { continue; }
                    if let Some(s) = self.windows.get_mut(&id) {
                        let ports = result.unwrap_or_else(|e| {
                            tracing::warn!("serial port scan: {e}");
                            s.app.extension_action(aster_core::extensions::Action::Notify(e.to_string()));
                            Vec::new()
                        });
                        s.app.serial_ports_ready(pane, ports);
                    }
                }
                StoreEvent::LocalSessionInfo(id, pane, result) => {
                    if let Some(s) = self.windows.get_mut(&id) { s.app.local_session_info(pane, result); }
                }
                StoreEvent::HotkeyRefused(id, key) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.global_hotkey_refused(&key); }
                }
                StoreEvent::ClipboardFailed(id) => {
                    if let Some(state) = self.windows.get_mut(&id) {
                        let text = aster_core::i18n::tf("Failed: {error}", &[("error", aster_core::i18n::t("Copy"))]);
                        state.app.extension_action(aster_core::extensions::Action::Notify(text));
                    }
                }
                StoreEvent::TerminalClipboard(id, target, ordered, result) => {
                    if let Some(s) = self.windows.get_mut(&id) {
                        let deliver = |target, result| crate::paste_image::deliver(&mut s.app, target, result);
                        if ordered { s.pastes.complete(target, result, deliver); }
                        else { crate::paste_image::deliver(&mut s.app, target, result); }
                    }
                }
                StoreEvent::SessionLog(id, pane, serial, active, error) => {
                    if let Some(s) = self.windows.get_mut(&id).filter(|s| s.app.terminal(pane).is_some()) {
                        s.app.session_log_status(pane, serial, active, None);
                        if let Some(error) = error {
                            let text = aster_core::i18n::tf("Session log failed: {error}", &[("error", &error)]);
                            s.app.extension_action(aster_core::extensions::Action::Notify(text));
                        }
                    }
                }
                StoreEvent::CrashClipboard(id, result) => { if let Some(s) = self.windows.get_mut(&id) { s.app.crash_clipboard(result); } }
                StoreEvent::ManagedSessions(id, request, result) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.managed_sessions(request, result); }
                }
                StoreEvent::ConfigChanged => self.reload_config(true),
                StoreEvent::Config(revision, stamp, source, config) => {
                    if self.writes.read_revision == revision && !self.raw_save_pending {
                        self.config_stamp = stamp;
                        let repaired = self.writes.read(config.as_ref().err().cloned().unwrap_or(ConfigStatus::Valid));
                        self.show_config_status(self.writes.status());
                        if let Ok(config) = config {
                            if !self.writes.pending() && *config != self.config {
                                self.apply_config(*config);
                            }
                        }
                        for state in self.windows.values_mut() {
                            state.app.set_config_editor_source(source.clone());
                        }
                        if repaired { self.save_config(self.config.to_text(), None); }
                    }
                }
                StoreEvent::StartMenuShortcut(window, result) => match result {
                    Ok(exists) => {
                        self.start_menu_shortcut = exists;
                        for state in self.windows.values_mut() {
                            state.app.set_start_menu_shortcut(exists);
                        }
                    }
                    Err(error) => {
                        tracing::warn!("Start menu shortcut: {error}");
                        if let Some(state) = window.and_then(|id| self.windows.get_mut(&id)) {
                            state.app.start_menu_shortcut_error(&error.localized());
                        }
                    }
                },
                StoreEvent::InstallationError(id, error) => {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.installation_error(&error.to_string());
                    }
                }
                StoreEvent::DefaultTerminal(window, result) => match result {
                    Ok(status) => {
                        self.default_terminal = status;
                        for state in self.windows.values_mut() {
                            state.app.set_default_terminal_state(status);
                        }
                    }
                    Err(error) => {
                        tracing::warn!("default terminal: {error}");
                        if let Some(state) = window.and_then(|id| self.windows.get_mut(&id)) {
                            state.app.default_terminal_error(&error.localized());
                        }
                    }
                },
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
                StoreEvent::History(reply) => match reply {
                    crate::command_history::Reply::Loaded(id, answer) => {
                        if let (Some(state), Some((request, result))) = (self.windows.get_mut(&id), answer.take()) {
                            state.app.history_loaded(request, result);
                        }
                    }
                    crate::command_history::Reply::Error(id, error) => {
                        if let Some(state) = self.windows.get_mut(&id) { state.app.command_history_error(&error); }
                    }
                },
                StoreEvent::ConfigStatus(revision, error, retry) => {
                    if self.writes.commit(revision, error) {
                        if retry { self.writes.schedule_retry(std::time::Instant::now()); }
                        if !self.raw_save_pending { self.reload_config(true); }
                        self.show_config_status(self.writes.status());
                    }
                }
                StoreEvent::RawConfigSaved(id, result) => {
                    self.raw_save_pending = false;
                    let refused = self.writes.finish_raw(result.is_ok());
                    match result {
                        Ok((text, config)) => {
                            let kept = refused.and_then(|base| crate::config_file::keep_refused_edits(&base, &self.config, &config).ok());
                            self.config_stamp = None;
                            self.apply_config(*config);
                            self.show_config_status(self.writes.status());
                            for (&window, state) in &mut self.windows {
                                if id == window {
                                    state.app.config_editor_saved(text.clone());
                                } else {
                                    state.app.set_config_editor_source(Ok(Some(text.clone())));
                                }
                            }
                            if let Some(kept) = kept.filter(|kept| *kept != self.config) { self.save_config(kept.to_text(), None); }
                        }
                        Err(error) => {
                            if let Some(state) = self.windows.get_mut(&id) {
                                state.app.config_editor_failed(error);
                            }
                            self.reload_config(true);
                        }
                    }
                }
                StoreEvent::RestartReady(revision, _, _) if !self.restart_revision.current(revision) => continue,
                StoreEvent::RestartReady(_, id, result) => match result {
                    Ok(exe) => self.prepare_restart_session(Restart::Settings(id), exe),
                    Err(error) => self.restart_error(Restart::Settings(id), &error),
                },
                StoreEvent::Checkpoint(revision, error) => {
                    if let Some(error) = self.checkpoint.as_mut().and_then(|store| store.confirm(revision, error)) {
                        tracing::warn!("session checkpoint: {error}");
                        let text = aster_core::i18n::tf("Cannot write {file}", &[("file", "session.json")]);
                        if let Some(window) = self.request_target().and_then(|id| self.windows.get_mut(&id)) {
                            window.app.extension_action(aster_core::extensions::Action::Notify(text));
                        }
                    }
                }
                StoreEvent::RestartSessionSaved(revision, cause, result) => {
                    if self.restart_revision.current(revision) { completed = Some((revision, cause, result)); }
                }
                StoreEvent::DefaultConfig(window, result) => match result {
                    Ok(path) => self.store_events.open::<P>(window, &path.to_string_lossy()),
                    Err(e) => {
                        tracing::error!("defaults.toml: {e}");
                        if let Some(s) = self.windows.get_mut(&window) {
                            s.app.settings_file_error(&aster_core::i18n::io_error(&e));
                        }
                    }
                },
                StoreEvent::SshPassword(window, request, result) => {
                    if let Some(state) = self.windows.get_mut(&window) { state.app.ssh_password_updated(request, result); }
                }
                StoreEvent::SshKeys(window, request, import, result) => {
                    if let Some(state) = self.windows.get_mut(&window) { state.app.ssh_key_files(request, import, result); }
                }
                StoreEvent::SshKeyImported(window, request, result) => {
                    if let Some(state) = self.windows.get_mut(&window) { state.app.ssh_identity_imported(request, result); }
                }
                StoreEvent::Known { window, pane, key, line, known } => {
                    if let Some(s) = self.windows.get_mut(&window) {
                        if s.app.password_prompt(pane).is_some_and(|p| p.key == key && p.line == line) {
                            s.app.secret_known(pane, known);
                        }
                    }
                }
                StoreEvent::TypeSecret { window, pane, session, request, enter, result } => {
                    let Some(state) = self.windows.get_mut(&window) else { continue };
                    if !state.app.accept_type_secret(pane, request) { continue; }
                    match result {
                        Ok(Some(value)) => {
                            if !self.sessions.get(&(window, pane)).filter(|s| s.id() == session).is_some_and(|s| s.type_secret(value, enter)) {
                                state.app.secret_input_error(None);
                            }
                        }
                        Ok(None) => state.app.secret_input_error(Some(VaultIssue::EntryMissing)),
                        Err(issue) => state.app.secret_input_error(Some(issue)),
                    }
                }
                StoreEvent::Fill { window, pane, session, key, request, result } => {
                    let Some(state) = self.windows.get_mut(&window) else { continue };
                    let Some(secret) = state.app.finish_secret_fill(pane, &key, request, result) else { continue };
                    let submitted = session.zip(self.sessions.get(&(window, pane))).is_some_and(|(expected, s)| s.fill_secret(expected, secret));
                    if !submitted { state.app.secret_input_error(None); }
                }
            }
        }
        if !self.store_rx.is_empty() { self.waker.wake(); }
        if let Some((revision, cause, result)) = completed {
            if self.restart_revision.current(revision) && !self.admit_restart(cause) { return; }
            self.drain_local_spawns();
            let history = self.config.terminal.remember_closed_tabs;
            if let Some(current) = self.restart_revision.confirm(revision, || Self::restart_layout(&self.windows, history)) {
                match result {
                    Ok(exe) if !current || self.resuming_shells() => self.prepare_restart_session(cause, exe),
                    Ok(exe) => {
                        crate::update::schedule_relaunch(exe);
                        self.finish_restart();
                        return;
                    }
                    Err(error) => self.restart_error(cause, &error),
                }
            }
        }
        if self.extension_actions.is_empty() { return; }
        let target = self.request_target().and_then(|id| self.windows.get_mut(&id));
        let mut target = target.map(|state| &mut state.app);
        let more = self.extension_actions.drain(|extension, action| {
            if !self.config.extensions.disabled.iter().any(|id| id == extension) {
                if let Some(app) = &mut target { app.extension_action(action); }
            }
        });
        if more { self.waker.wake(); }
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
