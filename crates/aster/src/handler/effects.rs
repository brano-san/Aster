use super::*;

pub(super) fn session_effect(effect: &Effect) -> bool {
    !matches!(effect, Effect::Cursor(_) | Effect::Timer(_))
}

pub(super) fn recycle_effects(app: Option<&mut App>, effects: Vec<Effect>) {
    if let Some(app) = app { app.recycle_effects(effects); }
}

impl<P: Platform> Handler<P> {
    pub(super) fn apply(&mut self, window: &Win<P>, mut maintain: bool) {
        let id = window.id();
        loop {
            let Some(state) = self.windows.get_mut(&id) else { return };
            let (mut effects, reply) = state.queued.pop_front().unwrap_or_else(|| (state.app.take_effects(), None));
            if effects.is_empty() && reply.is_none() {
                break;
            }
            if self.windows.len() == 1 && !self.closing_session && effects.iter().any(|e| matches!(e, Effect::Close)) {
                self.save_session();
                self.closing_session = self.window_content.is_empty();
            }
            let mut accepted = false;
            for e in effects.drain(..) {
                maintain |= session_effect(&e);
                match e {
                    Effect::Write { pane, origin: Some(origin), bytes } if reply.is_some() => {
                        accepted = self.queue_input(id, pane, Some(origin), crate::session::SessionInput::Keys(bytes));
                    }
                    Effect::StreamPaste { pane, origin, job } if reply.is_some() => {
                        accepted = self.queue_input(id, pane, Some(origin), crate::session::SessionInput::Paste(job));
                    }
                    other => self.effect(window, other),
                }
            }
            recycle_effects(self.windows.get_mut(&id).map(|state| &mut state.app), effects);
            if let Some(reply) = reply {
                let _ = reply.send(if accepted { Ok(String::new()) } else { Err("pane does not accept input".into()) });
            }
            if let Err(failed) = self.foreground.flush(id, P::foreground_children, || {
                let events = self.store_events.clone();
                move |id, answers| events.post(StoreEvent::ForegroundChildren(id, answers))
            }) {
                if let Some(s) = self.windows.get_mut(&id) {
                    crate::foreground_probe::deliver(Err(failed), |batch| s.app.foreground_children_ready(batch));
                }
            }
        }
        if let Some(state) = self.windows.get_mut(&id) {
            if let Some(pane) = state.preview.filter(|&pane| state.app.files_page().is_none_or(|page| page.pane != pane)) {
                if let Some(remote) = self.sessions.get_mut(&(id, pane)).and_then(|session| session.remote.as_mut()) { remote.cancel_preview(); }
                state.preview = None;
            }
            state.views.retain(|pane| state.app.terminal(pane).is_some());
            if maintain { state.output.retain(|pane, _| state.app.terminal(*pane).is_some()); }
            if !state.app.animations() {
                state.quake.advance(window, false, state.app.clock());
            }
            let drawable = window.can_draw() && state.surface.ready();
            state.flow.set_drawable(drawable);
            if !drawable { self.idle_uploads.hidden(id, &mut state.gfx.uploads); }
            if state.app.needs_redraw() && drawable {
                window.request_redraw();
            }
        }
        if maintain { self.sync_sleep_guard(); }
        if self.config.terminal.persistent_sessions { self.checkpoint_schedule.request(); }
    }

    pub(super) fn effect(&mut self, window: &Win<P>, effect: Effect) {
        let id = window.id();
        match effect {
            Effect::Spawn { pane, launch, terminal, reconnecting } => self.spawn(id, pane, launch, terminal, reconnecting),
            Effect::ProjectCommands(request_id, request) => {
                self.store_events.request("aster-project-commands", request,
                    move |request| StoreEvent::ProjectCommands(id, request_id, crate::project_commands::load::<P>(request)),
                    |_, error| StoreEvent::ProjectCommands(id, request_id, Err(error)));
            }
            Effect::AppendHistory(entry) => {
                if let Err(error) = self.history_jobs.send(crate::command_history::Job::Append(id, entry)) {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.command_history_error(&error.to_string()); }
                }
            }
            Effect::ReadHistory(request) => {
                if let Err(error) = self.history_jobs.send(crate::command_history::Job::Read(id, request)) {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.history_loaded(request, Err(error.to_string())); }
                }
            }
            Effect::DiscardPendingInput(pane) => self.local_spawns.discard_input(pane),
            Effect::StreamPaste { pane, origin, job } => self.stream_paste(id, pane, origin, job),
            Effect::Write { pane, origin, bytes } => self.write_input(id, pane, origin, bytes),
            Effect::RefreshContainers => self.refresh_containers(),
            Effect::ListSerialPorts(pane) => self.list_serial_ports(id, pane),
            Effect::SerialControl { pane, control } => {
                if let Some(command) = self.serials.get_mut(&(id, pane)).and_then(|serial| serial.control(control)) {
                    if let Some(session) = self.sessions.get(&(id, pane)) { session.serial_control(command); }
                }
            }
            Effect::Resize { pane, cols, rows } => self.resize_session(id, pane, cols, rows),
            Effect::Kill { pane, host_id } => self.kill_session(id, pane, host_id),
            Effect::SetPrimarySelection(text) => window.set_primary_selection(&text),
            Effect::RequestPrimaryPaste(target) => self.paste_primary_selection(window, target),
            Effect::SetClipboard(text) => window.set_clipboard_text(&text),
            Effect::SetClipboardHtml { text, html } => window.set_clipboard_html(&text, &html),
            Effect::SessionLog(pane, job) => {
                if let Some(session) = self.sessions.get(&(id, pane)) { session.set_log(job); }
            }
            Effect::LogMask(patterns) => {
                for ((window, _), session) in &self.sessions {
                    if *window == id { session.log_mask(patterns.clone()); }
                }
            }
            Effect::ExportBuffer { pane, text, archive, patterns } => self.export(id, pane, |_, terminal, wake| {
                crate::session::OutputFile::buffer(text, archive, patterns).save(pane, P::downloads_dir, terminal, wake);
            }),
            Effect::SaveState { pane, text } => self.export(id, pane, |_, terminal, wake| {
                crate::session::OutputFile::State(text).save(pane, P::downloads_dir, terminal, wake);
            }),
            Effect::ExportInspection { source, viewer } => self.export(id, source, |state, terminal, wake| {
                if let Some(viewer) = state.app.terminal(viewer) {
                    crate::session::export_inspection(source, P::downloads_dir, terminal, viewer.clone(), wake, state.app.output_patterns());
                }
            }),
            Effect::CopyRawOutput(pane) => self.copy_raw_output(window, pane),
            Effect::RequestTargetedPaste(target) => self.request_paste(window, target),
            Effect::ListFontFaces(family) => self.list_font_faces(id, family),
            Effect::LoadDebug { source, size, options } => self.load_debug_view(id, source, size, options),
            Effect::SaveOutput { pane } => self.export(id, pane, |state, terminal, wake| {
                state.output.get(&pane).cloned().unwrap_or_default().save(pane, P::downloads_dir, terminal, wake, state.app.output_patterns());
            }),
            Effect::SaveFixture { pane } => self.export(id, pane, |state, terminal, wake| {
                crate::session::save_fixture(pane, P::downloads_dir, terminal, wake, state.app.output_patterns());
            }),
            Effect::RequestVaultPaste(input) => self.request_paste(window, PasteTarget::Vault(input)),
            Effect::RequestConfigPaste(request) => self.request_paste(window, PasteTarget::ConfigEditor(request)),
            Effect::SaveSchemeChange { text, old, new } => self.save_config(text, Some((&old, new.as_deref()))),
            Effect::SaveConfig(text) => self.save_settings(window, text),
            Effect::RetrySettings => self.retry_settings(),
            Effect::DiscardSettings => self.discard_settings(),
            Effect::SaveRawConfig { text, expected } => self.save_raw_config(id, text, expected),
            Effect::SetSyncToken { url, token } => self.set_sync_token(id, url, token),
            Effect::ConfigSync(operation) => self.request_config_sync(operation),
            Effect::Restart => self.request_restart(id),
            Effect::Open(target) => self.store_events.open::<P>(id, &target),
            Effect::CrashSafeMode(safe) => self.answer_safe_mode(id, safe),
            Effect::WindowFrame(frame) => window.set_frame(frame),
            Effect::FindFile(work) => {
                let events = self.store_events.clone();
                self.store_events.file_search(id, work, move |work| crate::file_finder::run::<P>(work, |update| events.post(StoreEvent::FileSearch(id, update))));
            }
            Effect::LocalSessionInfo(pane) => self.read_session_info(id, pane),
            Effect::CopyCrashReport(path) => self.read_crash_report(id, path),
            Effect::ManagedSessions { request, kill } => self.read_managed_sessions(id, request, kill),
            Effect::ReadArchive { pane, request, line, snapshot } => self.read_archive(id, pane, request, line, snapshot),
            Effect::ReadGit { pane, version, job } => self.read_git_diff(id, pane, version, job),
            Effect::ViewFile { path, target } => self.view_file(id, path, target),
            Effect::OpenOutputPath { viewer, target, reported_cwd, initial_cwd, pid, editor } => self.open_output_path(id, viewer, target, editor, move || {
                reported_cwd.filter(|cwd| std::path::Path::new(cwd).is_absolute())
                    .or_else(|| pid.and_then(crate::process_folder::current::<P>))
                    .or(initial_cwd)
            }),
            Effect::SearchSessions(request) => {
                self.search_requests.send(id, SearchWork::Sessions(request));
            }
            Effect::SearchPane(request) => {
                self.search_requests.send(id, SearchWork::Pane(request));
            }
            Effect::RecentProfiles(recent) => self.remember_profiles(recent),
            Effect::OpenConfigFile => {
                if let Some(path) = &self.config_path {
                    self.store_events.open::<P>(id, &path.to_string_lossy());
                }
            }
            Effect::StartMenuShortcut(create) => {
                let events = self.store_events.clone();
                self.shell_integration.shortcut(Some(create), move |result| events.post(StoreEvent::StartMenuShortcut(Some(id), result)));
            }
            Effect::InstallForUser => self.install_for_user(id),
            Effect::DefaultTerminal(enabled) => {
                let events = self.store_events.clone();
                self.desktop.send(move || events.post(StoreEvent::DefaultTerminal(Some(id), P::set_default_terminal(enabled))));
            }
            Effect::RevealConfigFile => self.reveal_config_file(),
            Effect::RevealFile(path) => self.desktop.send(move || P::reveal_file(&path)),
            Effect::TerminalImport { id: request_id, request } => self.import_from_terminal(id, request_id, request),
            Effect::ReadSchemeFiles { paths } => self.read_scheme_files(id, paths),
            Effect::OpenText { name, text } => self.open_text(id, name, text),
            Effect::DiagnosticsReport => self.open_diagnostics(id),
            Effect::OpenLog | Effect::OpenConfigFolder => {
                if let Some(dir) = self.config_path.as_deref().and_then(|p| p.parent()) {
                    self.store_events.open::<P>(id, &dir.to_string_lossy());
                }
            }
            Effect::CheckConfigFile => self.reload_config(true),
            Effect::ApplicationsMenu(install) => self.update_launcher(&self.config, Some((id, install))),
            Effect::ShowDefaultConfig => self.show_default_config(id),
            Effect::Title(t) => window.set_title(&t),
            Effect::Cursor(c) => window.set_cursor(c),
            Effect::MoveWindow => window.begin_move(),
            Effect::Minimize => window.minimize(),
            Effect::Quit => window.request_quit(),
            Effect::ToggleWindow => self.toggle_window(window),
            Effect::ToggleMaximize => window.toggle_maximize(),
            Effect::ToggleFullscreen => self.toggle_fullscreen(window),
            Effect::Progress(progress) => window.set_progress(progress),
            Effect::Close => self.close_window(window),
            Effect::SaveAllWindowsSnapshot(name) => self.snapshot_windows(id, name),
            Effect::NewWindow => self.open_new_window(window, WindowContent::Default),
            Effect::NewProfileWindow(profile) => self.open_new_window(window, WindowContent::Profile(profile)),
            Effect::OpenSnapshotWindow(name, saved) => self.open_new_window(window, WindowContent::Snapshot(name, saved)),
            Effect::Timer(ms) => self.set_window_timer(window, ms),
            Effect::Attention => window.request_attention(),
            Effect::Notify(notification) => {
                self.notifications.register(&notification);
                window.notify(notification);
            }
            Effect::WithdrawNotification(ticket) => window.withdraw_notification(ticket),
            Effect::ForegroundChild { request, pid } => self.foreground.push(request, pid),
            Effect::ProbeCommand { request, pids } => self.probe_command(id, request, pids),
            Effect::CheckSecret { pane, key } => self.check_secret(id, pane, key),
            Effect::TypeSecret { pane, entry, enter, request } => self.read_typed_secret(id, pane, entry, enter, request),
            Effect::FillSecret { pane, key } => self.read_prompt_secret(id, pane, key),
            Effect::SaveSecret { key, value } => {
                self.window_secrets(id).use_secret(SecretUse::Write(key, Some(value.into())), self.store_events.save_reply(id));
            }
            Effect::SshPassword { request, destination, options, value } => self.update_ssh_password(id, request, destination, options, value),
            Effect::BrowseSshKeys { request, directory, import } => self.browse_ssh_keys(id, request, directory, import),
            Effect::SshInteractive { pane, answer } => self.answer_ssh_prompt(id, pane, answer),
            Effect::RemoteShell { pane, command } => self.open_remote_shell(id, pane, command),
            Effect::SshHostKey { pane, answer } => {
                if let Some(remote) = self.sessions.get(&(id, pane)).and_then(|session| session.remote.as_ref()) {
                    let _ = remote.input.send(aster_ssh::console::Input::HostKey(answer));
                }
            }
            Effect::ListPaneWindows(pane) => self.list_pane_windows(id, pane),
            Effect::MovePaneWindow { pane, target: Some(target), .. } => {
                if !self.move_window_pane(id, target, pane) { if let Some(s) = self.windows.get_mut(&id) { s.app.pane_move_failed(); } }
            }
            Effect::MovePaneWindow { pane, point, target: None } => self.open_pane_window(window, pane, point),
            Effect::WorkspaceRoot(pane, dir) => self.find_workspace_root(id, pane, dir),
            Effect::ApplyEnvSet { pane, generation, shell, set } => self.prepare_environment(id, pane, generation, shell, set),
            Effect::LayoutWorktree(work) => self.create_layout_worktree(id, work),
            Effect::FindExecutable { pane, generation, seq, word } => {
                self.tasks.suggestions.submit(crate::latest::Job { window: id, pane, request: seq, data: (generation, word) });
                self.start_suggestion();
            }
            Effect::GitStatus { pane, dir, request } => {
                self.tasks.status.submit(crate::latest::Job { window: id, pane, request, data: dir });
                self.start_status_checks();
            }
            Effect::SshForward { pane, command } => {
                if let Some(remote) = self.sessions.get(&(id, pane)).and_then(|session| session.remote.as_ref()) {
                    let _ = remote.input.send(aster_ssh::console::Input::Forward(command));
                }
            }
            Effect::ImportSshIdentity { request, path } => self.import_ssh_identity(id, request, path),
            Effect::UnlockConfig { request, passphrase } => self.unlock_config(id, request, passphrase),
            Effect::CancelConfigUnlock if self.config_startup == ConfigStartup::Prompt => self.skip_config(window),
            Effect::CancelConfigUnlock => {}
            Effect::VaultAccessInput(password) => self.answer_vault_access(id, password),
            Effect::ProtectConfig { request, enabled, passphrase } => self.protect_config(id, request, enabled, passphrase),
            Effect::VaultCreate { passphrase } => self.vault_command(id, VaultCommand::Create(passphrase.into())),
            Effect::VaultUnlock { passphrase } => self.vault_command(id, VaultCommand::Unlock(passphrase.into())),
            Effect::VaultLock => self.vault_command(id, VaultCommand::Lock),
            Effect::VaultChange { old, new } => self.vault_command(id, VaultCommand::Change { old: old.into(), new: new.into() }),
            Effect::VaultErase { passphrase } => self.vault_command(id, VaultCommand::Erase(passphrase.map(Into::into))),
            Effect::VaultManage { action, passphrase, request } => {
                let events = self.store_events.clone();
                let Some(state) = self.windows.get(&id) else { return };
                self.secrets.manage(action, passphrase, state.imports.1.clone(), move |result| events.post(StoreEvent::VaultReply(id, request, result)));
            }
            Effect::SendFiles { pane, files } => {
                if let Some(s) = self.sessions.get(&(id, pane)) {
                    s.send_files(files);
                }
            }
            Effect::CancelTransfer { pane } => {
                if let Some(s) = self.sessions.get(&(id, pane)) {
                    s.cancel_transfer();
                }
            }
            Effect::AcceptTransfer { pane } => {
                if let Some(s) = self.sessions.get(&(id, pane)) {
                    s.accept_transfer();
                }
            }
            Effect::Files { pane, request } => self.request_files(id, pane, request),
            Effect::Surface { backdrop, blur } => self.set_window_surface(window, backdrop, blur),
            Effect::LoadBackgroundImage { revision, path } => self.load_background_image(id, revision, path),
            Effect::Beep => self.ring_bell(window),
            Effect::ImeArea(r) => window.set_ime_area(r),
            Effect::Extension(request) => self.extensions.send(id, request),
            Effect::Update(request) => self.request_update(id, request),
        }
    }

    fn request_paste(&mut self, window: &Win<P>, target: PasteTarget) {
        let id = window.id();
        let Some(state) = self.windows.get_mut(&id) else { return };
        let Some(target) = state.app.bind_paste(Some(target)) else { return };
        let images = state.app.wants_clipboard_image(target);
        if images {
            let Some(destination) = state.app.image_paste_target() else { return };
            if state.pastes.first().is_some_and(|t| !state.app.wants_clipboard_image(t)) {
                state.pastes = Default::default();
            }
            if !state.pastes.begin(destination, target) {
                state.app.clipboard_failed(target, &std::io::ErrorKind::ResourceBusy.into());
                return;
            }
        }
        let events = self.store_events.clone();
        let worker = self.paste_images.clone();
        let result = window.terminal_clipboard(images, Box::new(move |data| {
            worker.submit(data, move |result| events.post(StoreEvent::TerminalClipboard(id, target, images, result)));
        }));
        if let Err(e) = result { self.store_events.post(StoreEvent::TerminalClipboard(id, target, images, Err(e))); }
    }

    fn paste_primary_selection(&mut self, window: &Win<P>, target: PasteTarget) {
        let id = window.id();
        let Some(target) = self.windows.get_mut(&id).and_then(|s| s.app.bind_paste(Some(target))) else { return };
        if let Some(text) = window.primary_selection_text(target) {
            if let Some(state) = self.windows.get_mut(&window.id()) { state.app.on_event(target.event(text)); }
        }
    }

    pub(super) fn clipboard_ready(&mut self, id: WindowId, target: PasteTarget, ordered: bool, result: std::io::Result<crate::paste_image::Content>) {
        if let Some(s) = self.windows.get_mut(&id) {
            let deliver = |target, result| crate::paste_image::deliver(&mut s.app, target, result);
            if ordered { s.pastes.complete(target, result, deliver); }
            else { crate::paste_image::deliver(&mut s.app, target, result); }
        }
    }
}
