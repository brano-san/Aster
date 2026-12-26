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
                self.closing_session = self.save_session();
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
                if let Some(remote) = self.remotes.get_mut(&(id, pane)) { remote.cancel_preview(); }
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
            Effect::StreamPaste { pane, origin, job } => {
                if self.serials.get(&(id, pane)).is_none_or(|s| matches!(s.keys(&[]), crate::serial::KeysAction::Write)) {
                    let input = crate::session::SessionInput::Paste(job);
                    self.queue_input(id, pane, Some(origin), input);
                }
            }
            Effect::Write { pane, origin, bytes } => {
                use crate::serial::KeysAction;
                match self.serials.get(&(id, pane)).map(|s| s.keys(&bytes)) {
                    Some(KeysAction::Reconnect) => {
                        if let Some(state) = self.windows.get_mut(&id) { state.app.serial_reconnecting(pane); }
                        if let Some(terminal) = self.windows.get(&id).and_then(|s| s.app.terminal(pane)).cloned() {
                            self.start_serial(id, pane, terminal);
                        }
                    }
                    Some(KeysAction::Close) => {
                        if let Some(s) = self.windows.get_mut(&id) {
                            s.app.close_pane(pane);
                        }
                    }
                    Some(KeysAction::Ignore) => {}
                    Some(KeysAction::Write) | None => {
                        self.queue_input(id, pane, origin, crate::session::SessionInput::Keys(bytes));
                    }
                }
            }
            Effect::RefreshContainers => {
                if self.scanning_containers { return; }
                let events = self.store_events.clone();
                let job = std::thread::Builder::new().name("aster-containers".into()).spawn(move || {
                    events.post(StoreEvent::Containers(crate::containers::discover::<P>()));
                });
                match job {
                    Ok(_) => self.scanning_containers = true,
                    Err(e) => tracing::warn!("container discovery: {e}"),
                }
            }
            Effect::ListSerialPorts(pane) => {
                let scan = self.scans.start((id, pane));
                let events = self.store_events.clone();
                let job = std::thread::Builder::new().name("aster-serial-ports".into()).spawn(move || {
                    events.post(serial_scan_result(id, pane, scan, crate::serial::ports()));
                });
                if let Err(e) = job { self.store_events.post(StoreEvent::SerialPorts(id, pane, scan, Err(e))); }
            }
            Effect::SerialControl { pane, control } => {
                if let Some(command) = self.serials.get_mut(&(id, pane)).and_then(|serial| serial.control(control)) {
                    if let Some(session) = self.sessions.get(&(id, pane)) { session.serial_control(command); }
                }
            }
            Effect::Resize { pane, cols, rows } => {
                if let Some(s) = self.sessions.get(&(id, pane)) {
                    s.pty.resize(cols, rows);
                } else if let Some(pending) = self.local_spawns.pending((id, pane)) {
                    pending.size = Some((cols, rows));
                }
            }
            Effect::Kill { pane, host_id } => {
                self.local_spawns.take_pending((id, pane));
                self.serials.remove(&(id, pane));
                self.remotes.remove(&(id, pane));
                self.stop_session(id, pane, host_id, false);
            }
            Effect::SetPrimarySelection(text) => window.set_primary_selection(&text),
            Effect::RequestPrimaryPaste(target) => {
                let Some(target) = self.windows.get_mut(&id).and_then(|s| s.app.bind_paste(Some(target))) else { return };
                if let Some(text) = window.primary_selection_text(target) {
                    if let Some(state) = self.windows.get_mut(&window.id()) { state.app.on_event(target.event(text)); }
                }
            }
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
            Effect::CopyRawOutput(pane) => {
                if let Some((raw, mask)) = self.windows.get(&id).and_then(|s| Some((s.output.get(&pane)?, s.app.output_patterns()))) {
                    let mut data = raw.snapshot();
                    if let Some(mask) = mask { mask.mask_bytes(&mut data); }
                    window.set_clipboard_text(&aster_core::debug_output::escape(&data));
                }
            }
            Effect::RequestTargetedPaste(target) => self.request_paste(window, target),
            Effect::ListFontFaces(family) => {
                self.store_events.request("aster-font-faces", family, move |family| {
                    let faces = P::font_faces(&family);
                    StoreEvent::FontFaces(id, family, Ok(faces))
                }, |family, error| StoreEvent::FontFaces(id, family, Err(error)));
            }
            Effect::LoadDebug { source, size, options } => {
                let events = self.store_events.clone();
                let result = std::thread::Builder::new().name("aster-debug-replay".into()).spawn(move || {
                    events.post(StoreEvent::DebugViewer(id, crate::session::load_debug_view(source, size, options).map_err(|e| e.to_string())));
                });
                if let Err(error) = result { self.store_events.post(StoreEvent::DebugViewer(id, Err(error.to_string()))); }
            }
            Effect::SaveOutput { pane } => self.export(id, pane, |state, terminal, wake| {
                state.output.get(&pane).cloned().unwrap_or_default().save(pane, P::downloads_dir, terminal, wake, state.app.output_patterns());
            }),
            Effect::SaveFixture { pane } => self.export(id, pane, |state, terminal, wake| {
                crate::session::save_fixture(pane, P::downloads_dir, terminal, wake, state.app.output_patterns());
            }),
            Effect::RequestVaultPaste(input) => self.request_paste(window, PasteTarget::Vault(input)),
            Effect::RequestConfigPaste(request) => self.request_paste(window, PasteTarget::ConfigEditor(request)),
            Effect::SaveSchemeChange { text, old, new } => self.save_config(text, Some((&old, new.as_deref()))),
            Effect::SaveConfig(text) => {
                self.save_config(text, None);
                if self.windows.keys().min() == Some(&id) {
                    self.apply_window_prefs(window);
                }
            }
            Effect::RetrySettings => self.retry_settings(),
            Effect::DiscardSettings => self.discard_settings(),
            Effect::SaveRawConfig { text, expected } => self.save_raw_config(id, text, expected),
            Effect::SetSyncToken { url, token } => {
                self.store_events.request("aster-sync-token", url, move |url| {
                    let result = crate::https_sync::set_token::<P>(&url, token).map_err(|issue| issue.message());
                    StoreEvent::SyncToken(id, url, result)
                }, |url, error| StoreEvent::SyncToken(id, url, Err(error)));
            }
            Effect::ConfigSync(operation) => self.request_config_sync(operation),
            Effect::Restart => self.request_restart(id),
            Effect::Open(target) => self.store_events.open::<P>(id, &target),
            Effect::CrashSafeMode(safe) => {
                if self.extension_startup != crate::crash::ExtensionStartup::AwaitingAnswer { return; }
                self.extension_startup = self.extension_startup.answer(safe);
                if safe {
                    crate::SAFE_MODE.store(true, std::sync::atomic::Ordering::Relaxed);
                    if let Some(s) = self.windows.get_mut(&id) { s.app.notify_safe_mode(); }
                } else if self.config_startup != ConfigStartup::Prompt { self.scan_extensions(&self.config); }
            }
            Effect::WindowFrame(frame) => window.set_frame(frame),
            Effect::FindFile(work) => {
                let events = self.store_events.clone();
                self.store_events.file_search(id, work, move |work| crate::file_finder::run::<P>(work, |update| events.post(StoreEvent::FileSearch(id, update))));
            }
            Effect::LocalSessionInfo(pane) => {
                let events = self.store_events.clone();
                let job = std::thread::Builder::new().name("aster-session-info".into()).spawn(move || {
                    events.post(StoreEvent::LocalSessionInfo(id, pane, P::session_info().map_err(|e| e.to_string())));
                });
                if let Err(e) = job { self.store_events.post(StoreEvent::LocalSessionInfo(id, pane, Err(e.to_string()))); }
            }
            Effect::CopyCrashReport(path) => {
                let events = self.store_events.clone();
                let job = std::thread::Builder::new().name("aster-crash-report".into()).spawn(move || {
                    events.post(StoreEvent::CrashClipboard(id, std::fs::read_to_string(path).map_err(|e| e.to_string())));
                });
                if let Err(e) = job { if let Some(s) = self.windows.get_mut(&id) { s.app.crash_clipboard(Err(e.to_string())); } }
            }
            Effect::ManagedSessions { request, kill } => {
                let events = self.store_events.clone();
                let job = std::thread::Builder::new().name("aster-session-manager".into()).spawn(move || {
                    let result = crate::pty_host::manage::<P>(kill).map(|sessions| sessions.into_iter().map(|s| aster_core::session_manager::Detached {
                        id: s.id, title: s.title, profile_id: s.profile_id, cwd: s.cwd,
                    }).collect()).map_err(|e| e.to_string());
                    events.post(StoreEvent::ManagedSessions(id, request, result));
                });
                if let Err(e) = job {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.managed_sessions(request, Err(e.to_string())); }
                }
            }
            Effect::ReadArchive { pane, request, line, snapshot } => {
                let events = self.store_events.clone();
                if let Some(state) = self.windows.get_mut(&id) {
                    state.archive.submit(snapshot, line, move |result| events.post(StoreEvent::ArchiveLine(id, pane, request, line, result)));
                }
            }
            Effect::ReadGit { pane, version, job } => {
                let Some(state) = self.windows.get_mut(&id).filter(|state| state.app.terminal(pane).is_some()) else { return };
                let closed = state.views.start(pane);
                self.store_events.request("aster-git-diff", job,
                    move |job| StoreEvent::GitDiff(id, pane, version, crate::git_diff::run::<P>(job, closed).map_err(|e| e.message())),
                    |_, error| StoreEvent::GitDiff(id, pane, version, Err(error)));
            }
            Effect::ViewFile { path, target } => {
                let origin = self.windows.get(&id).and_then(|s| s.app.block_origin());
                let reply = move |path, result| StoreEvent::FileViewer(id, aster_core::file_viewer::Source::Local(path), result, None, target, origin);
                self.store_events.request("aster-file-viewer", path, move |path| {
                    let result = crate::file_viewer::local(&path).map_err(|e| e.message());
                    reply(path, result)
                }, |path, error| reply(path, Err(error)));
            }
            Effect::OpenOutputPath { viewer, target, reported_cwd, initial_cwd, pid, editor } => {
                let origin = self.windows.get(&id).and_then(|s| s.app.block_origin());
                let events = self.store_events.clone();
                aster_platform::open_queue::launch(move || {
                    let cwd = reported_cwd.filter(|cwd| std::path::Path::new(cwd).is_absolute())
                        .or_else(|| pid.and_then(crate::process_folder::current::<P>))
                        .or(initial_cwd);
                    if viewer {
                        if let Some((path, location)) = crate::output_path::local_target(&target, cwd.as_deref()).filter(|(p, _)| p.is_file()) {
                            let result = crate::file_viewer::local(&path).map_err(|e| e.message());
                            events.post(StoreEvent::FileViewer(id, aster_core::file_viewer::Source::Local(path), result, location.map(|l| l.line as usize), None, origin));
                            return Ok(None);
                        }
                    }
                    crate::output_path::open::<P>(&target, cwd.as_deref(), &editor, |path| events.open::<P>(id, path))
                }, self.store_events.open_reply(id));
            }
            Effect::SearchSessions(request) => {
                self.search_requests.send(id, SearchWork::Sessions(request));
            }
            Effect::SearchPane(request) => {
                self.search_requests.send(id, SearchWork::Pane(request));
            }
            Effect::RecentProfiles(recent) => {
                for s in self.windows.values_mut() {
                    s.app.set_recent(recent.clone());
                }
                self.recent = recent;
                self.refresh_jump_list();
            }
            Effect::OpenConfigFile => {
                if let Some(path) = &self.config_path {
                    self.store_events.open::<P>(id, &path.to_string_lossy());
                }
            }
            Effect::StartMenuShortcut(create) => {
                let events = self.store_events.clone();
                self.shell_integration.shortcut(Some(create), move |result| events.post(StoreEvent::StartMenuShortcut(Some(id), result)));
            }
            Effect::InstallForUser => {
                let events = self.store_events.clone();
                self.desktop.send(move || {
                    if let Err(error) = P::start_user_install() {
                        events.post(StoreEvent::InstallationError(id, error));
                    }
                });
            }
            Effect::DefaultTerminal(enabled) => {
                let events = self.store_events.clone();
                self.desktop.send(move || events.post(StoreEvent::DefaultTerminal(Some(id), P::set_default_terminal(enabled))));
            }
            Effect::RevealConfigFile => {
                if let Some(path) = self.config_path.clone() {
                    if let Err(error) = std::thread::Builder::new().name("aster-reveal-config".into()).spawn(move || P::reveal_file(&path)) {
                        tracing::error!("reveal config file: {error}");
                    }
                }
            }
            Effect::RevealFile(path) => self.desktop.send(move || P::reveal_file(&path)),
            Effect::TerminalImport { id: request_id, request } => {
                let events = self.store_events.clone();
                let job = std::thread::Builder::new().name("aster-terminal-import".into()).spawn(move || {
                    events.post(StoreEvent::TerminalImport(id, request_id, crate::terminal_import::read::<P>(request)));
                });
                if let Err(e) = job { self.store_events.post(StoreEvent::TerminalImport(id, request_id, Err(e.to_string()))); }
            }
            Effect::ReadSchemeFiles { paths } => {
                let folder = self.config_path.as_deref().and_then(|p| p.parent()).map(|dir| dir.join("schemes"));
                let events = self.store_events.clone();
                let spawned = std::thread::Builder::new().name("aster-schemes".into()).spawn(move || {
                    let files = crate::scheme_files::read(paths, folder.as_deref(), |dir| events.open::<P>(id, &dir.to_string_lossy()));
                    events.post(StoreEvent::SchemeFiles(id, files));
                });
                if let Err(error) = spawned {
                    tracing::error!("scheme import: {error}");
                }
            }
            Effect::OpenText { name, text } => {
                let safe: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).collect();
                let name = if safe.is_empty() { "export.txt".to_owned() } else { safe };
                self.store_events.export(id, self.config_dir(), "aster-export", name, move |dir, name| {
                    crate::export_file::create(&dir.join("exports"), name, |file| file.write_all(text.as_bytes()))
                });
            }
            Effect::DiagnosticsReport => {
                let memory = self.windows.get(&id).and_then(|w| w.app.focused_terminal()).map_or(0, |t| t.lock().image_memory());
                let marks = self.windows.get(&id).and_then(|w| w.app.active_ssh_marks());
                self.store_events.export(id, self.config_dir(), "aster-diagnostics", "diagnostics.txt".into(), move |dir, name| {
                    let (mut report, _) = crate::doctor::report::<P>();
                    report.push_str(&format!("\nActive pane image memory: {memory} bytes\n"));
                    if let Some(marks) = marks { report.push_str(if marks { "\nSSH shell marks: seen\n" } else { "\nSSH shell marks: not seen\n" }); }
                    let path = dir.join(name);
                    std::fs::write(&path, report).map(|()| path)
                });
            }
            Effect::OpenLog | Effect::OpenConfigFolder => {
                if let Some(dir) = self.config_path.as_deref().and_then(|p| p.parent()) {
                    self.store_events.open::<P>(id, &dir.to_string_lossy());
                }
            }
            Effect::CheckConfigFile => self.reload_config(true),
            Effect::ApplicationsMenu(install) => self.update_launcher(&self.config, Some((id, install))),
            Effect::ShowDefaultConfig => {
                if let Some(dir) = self.config_path.as_deref().and_then(|p| p.parent()).map(ToOwned::to_owned) {
                    let events = self.store_events.clone();
                    if !self.secrets.sync_config(move |_| {
                        events.post(StoreEvent::DefaultConfig(id, crate::config_file::write_defaults(&dir)));
                        None
                    }) {
                        self.store_events.post(StoreEvent::DefaultConfig(id, Err(std::io::ErrorKind::WouldBlock.into())));
                    }
                }
            }
            Effect::Title(t) => window.set_title(&t),
            Effect::Cursor(c) => window.set_cursor(c),
            Effect::MoveWindow => window.begin_move(),
            Effect::Minimize => window.minimize(),
            Effect::Quit => window.request_quit(),
            Effect::ToggleWindow => self.toggle_window(window),
            Effect::ToggleMaximize => window.toggle_maximize(),
            Effect::ToggleFullscreen => {
                window.toggle_fullscreen();
                if let Some(s) = self.windows.get_mut(&id) {
                    s.app.set_fullscreen(window.is_fullscreen());
                }
            }
            Effect::Progress(progress) => window.set_progress(progress),
            Effect::Close => self.close_window(window),
            Effect::SaveAllWindowsSnapshot(name) => {
                let Some(state) = self.windows.get(&id) else { return };
                let mut others: Vec<_> = self.windows.iter().filter(|(other, _)| **other != id).collect();
                others.sort_unstable_by_key(|(id, _)| **id);
                let (config, snapshot) = state.app.build_window_snapshot(&name, Some(others.into_iter().map(|(_, s)| &s.app).collect()));
                if let Some(state) = self.windows.get_mut(&id) { state.app.store_snapshot(config, snapshot); }
            }
            Effect::NewWindow | Effect::NewProfileWindow(_) | Effect::OpenSnapshotWindow(..) => {
                let content = match effect {
                    Effect::NewProfileWindow(profile) => WindowContent::Profile(profile),
                    Effect::OpenSnapshotWindow(name, window) => WindowContent::Snapshot(name, window),
                    _ => WindowContent::Default,
                };
                let request = self.window_content.add(id, content);
                window.open_window_for(request, WindowOptions { frame: self.config.appearance.window_frame, title: "Aster".into(), placement: None, dark: self.windows.get(&id).is_none_or(|s| s.app.is_dark()), visible: true });
            }
            Effect::Timer(ms) => {
                if let Some(s) = self.windows.get_mut(&id) {
                    let ms = if s.quake.target().is_some() { ms.min(crate::quake::FRAME_MS) } else { ms };
                    window.set_timer(s.surface.schedule(std::time::Instant::now(), ms));
                }
            }
            Effect::Attention => window.request_attention(),
            Effect::Notify(notification) => {
                self.notifications.register(&notification);
                window.notify(notification);
            }
            Effect::WithdrawNotification(ticket) => window.withdraw_notification(ticket),
            Effect::ForegroundChild { request, pid } => self.foreground.push(request, pid),
            Effect::ProbeCommand { request, pids } => {
                let events = self.store_events.clone();
                let started = std::thread::Builder::new().name("aster-command-probe".into()).spawn(move || {
                    let busy = P::probe_children(&pids).ok().map(|names| !names.is_empty());
                    events.post(StoreEvent::CommandProbe { request, busy });
                });
                if let Err(e) = started {
                    tracing::error!("command probe: {e}");
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.command_probe_finished(request, None);
                    }
                } else {
                    self.command_routes.start(request, id);
                }
            }
            Effect::CheckSecret { pane, key } => {
                if self.config.vault.remember_minutes == 0 && self.vault_view.configured {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.secret_known(pane, self.vault_view.entries.iter().any(|entry| entry.key == key));
                    }
                } else if let Some(prompt) = self.windows.get(&id).and_then(|s| s.app.password_prompt(pane)) {
                    let line = prompt.line;
                    let events = self.store_events.clone();
                    self.secrets.read(key.clone(), move |secret| events.post(StoreEvent::Known { window: id, pane, key, line, known: secret.is_some() }));
                }
            }
            Effect::TypeSecret { pane, entry, enter, request } => {
                if let Some(session) = self.sessions.get(&(id, pane)).map(Session::id) {
                    let events = self.store_events.clone();
                    self.window_secrets(id).use_secret(SecretUse::ReadEntry(entry), move |result| {
                        events.post(StoreEvent::TypeSecret { window: id, pane, session, request, enter, result });
                    });
                } else if let Some(state) = self.windows.get_mut(&id) {
                    state.app.accept_type_secret(pane, request);
                    state.app.secret_input_error(None);
                }
            }
            Effect::FillSecret { pane, key } => {
                if let Some(request) = self.windows.get(&id).and_then(|s| s.app.pending_secret_fill(pane)) {
                    let events = self.store_events.clone();
                    let session = self.sessions.get(&(id, pane)).map(Session::id);
                    self.window_secrets(id).use_secret(SecretUse::Read(key.clone()), move |result| {
                        events.post(StoreEvent::Fill { window: id, pane, session, key, request, result });
                    });
                }
            }
            Effect::SaveSecret { key, value } => {
                self.window_secrets(id).use_secret(SecretUse::Write(key, Some(value.into())), self.store_events.save_reply(id));
            }
            Effect::SshPassword { request, destination, options, value } => self.update_ssh_password(id, request, destination, options, value),
            Effect::BrowseSshKeys { request, directory, import } => self.browse_ssh_keys(id, request, directory, import),
            Effect::SshInteractive { pane, answer } => {
                if let Some(remote) = self.remotes.get(&(id, pane)) {
                    let message = if answer.answers.is_none() { aster_ssh::console::Input::Close } else { aster_ssh::console::Input::Interactive(answer) };
                    let _ = remote.input.send(message);
                }
            }
            Effect::RemoteShell { pane, command } => {
                let owner = self.pane_owner(id, pane);
                if !self.remotes.get(&(owner, pane)).is_some_and(|remote| remote.input.send(aster_ssh::console::Input::RemoteShell(command)).is_ok()) {
                    if let Some(w) = self.windows.get_mut(&id) { w.app.remote_shell_unavailable(); }
                }
            }
            Effect::SshHostKey { pane, answer } => {
                if let Some(remote) = self.remotes.get(&(id, pane)) {
                    let _ = remote.input.send(aster_ssh::console::Input::HostKey(answer));
                }
            }
            Effect::ListPaneWindows(pane) => {
                let mut rows: Vec<_> = self.windows.iter().filter(|(other, _)| **other != id)
                    .map(|(&other, state)| (other, state.app.active_title())).collect();
                rows.sort_by_key(|r| r.0);
                if let Some(source) = self.windows.get_mut(&id) { source.app.pane_windows(pane, rows); }
            }
            Effect::MovePaneWindow { pane, target: Some(target), .. } => {
                if !self.move_window_pane(id, target, pane) { if let Some(s) = self.windows.get_mut(&id) { s.app.pane_move_failed(); } }
            }
            Effect::MovePaneWindow { pane, point, target: None } => {
                let placement = point.and_then(|(dx, dy)| window.screen_position().map(|(x, y)| aster_platform::Placement {
                    x: x.saturating_add(dx), y: y.saturating_add(dy), maximized: false, ..window.placement()
                }));
                let request = self.window_content.add(id, WindowContent::Pane(id, pane));
                window.open_window_for(request, WindowOptions { frame: self.config.appearance.window_frame, title: "Aster".into(), placement, dark: window.is_dark_mode(), visible: true });
            }
            Effect::WorkspaceRoot(pane, dir) => {
                self.store_events.request("aster-workspace-root", dir, move |dir| {
                    let root = crate::git_info::root::<P>(&dir);
                    StoreEvent::WorkspaceRoot(id, pane, dir, root)
                }, |dir, _| StoreEvent::WorkspaceRoot(id, pane, dir, None));
            }
            Effect::ApplyEnvSet { pane, generation, shell, set } => {
                let secrets = self.window_secrets(id);
                self.store_events.request("aster-env-set", set,
                    move |set| StoreEvent::EnvSet(id, pane, generation, crate::environment_set::prepare::<P>(shell, set, secrets)),
                    |_, _| StoreEvent::EnvSet(id, pane, generation, None));
            }
            Effect::LayoutWorktree(work) => {
                self.store_events.request("aster-layout-worktree", work, move |work| {
                    let result = crate::git_info::worktree::<P>(&work.folder, &work.branch);
                    StoreEvent::LayoutWorktree(id, work, result)
                }, |work, error| StoreEvent::LayoutWorktree(id, work, Err(error)));
            }
            Effect::FindExecutable { pane, generation, seq, word } => {
                self.tasks.suggestions.submit(crate::latest::Job { window: id, pane, request: seq, data: (generation, word) });
                self.start_suggestion();
            }
            Effect::GitStatus { pane, dir, request } => {
                self.tasks.status.submit(crate::latest::Job { window: id, pane, request, data: dir });
                self.start_status_checks();
            }
            Effect::SshForward { pane, command } => {
                if let Some(remote) = self.remotes.get(&(id, pane)) {
                    let _ = remote.input.send(aster_ssh::console::Input::Forward(command));
                }
            }
            Effect::ImportSshIdentity { request, path } => {
                let events = self.store_events.clone();
                let Some(state) = self.windows.get(&id) else { return };
                self.window_secrets(id).until_closed(state.imports.1.clone()).use_secret(SecretUse::ImportSshIdentity(path), move |result| {
                    events.post(StoreEvent::SshKeyImported(id, request, result.ok().flatten()));
                });
            }
            Effect::UnlockConfig { request, passphrase } => self.unlock_config(id, request, passphrase),
            Effect::CancelConfigUnlock if self.config_startup == ConfigStartup::Prompt => {
                let access = self.config_access.clone();
                self.secrets.sync_config(move |_| {
                    if let Err(e) = with_access(&access, |guard| { guard.skip(); Ok(()) }) { tracing::error!("skip config: {e}"); }
                    None
                });
                self.finish_config_start(window, None);
            }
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
            Effect::Files { pane, request } => {
                let failed = request.failure(aster_core::i18n::t("the connection is closed").into());
                if matches!(request, aster_core::files::FileRequest::View { preview: true, .. }) {
                    if let Some(state) = self.windows.get_mut(&id) {
                        if let Some(old) = state.preview.replace(pane).filter(|old| *old != pane) {
                            if let Some(remote) = self.remotes.get_mut(&(id, old)) { remote.cancel_preview(); }
                        }
                    }
                }
                let sent = self.remotes.get_mut(&(id, pane)).is_some_and(|r| r.submit(request, &self.downloads, &failed));
                if !sent {
                    if let Some(s) = self.windows.get_mut(&id) {
                        s.app.files_reply(pane, failed);
                    }
                }
            }
            Effect::Surface { backdrop, blur } => {
                let got = window.set_surface(backdrop, blur);
                if let Some(s) = self.windows.get_mut(&id) {
                    s.app.set_surface(got.translucent, got.backdrop);
                }
            }
            Effect::LoadBackgroundImage { revision, path } => {
                let mut path = PathBuf::from(path);
                if path.is_relative() {
                    if let Some(base) = self.config_path.as_deref().and_then(std::path::Path::parent) {
                        path = base.join(path);
                    }
                }
                let events = self.store_events.clone();
                if let Err(error) = crate::background::request(path, move |bitmap| {
                    events.post(StoreEvent::BackgroundImage { window: id, revision, bitmap });
                }) {
                    tracing::warn!("background image worker: {error}");
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.background_image_loaded(revision, None);
                    }
                }
            }
            Effect::Beep => {
                if !P::beep() {
                    if let Some(s) = self.windows.get_mut(&id) {
                        s.app.flash_bell();
                        window.request_redraw();
                    }
                }
            }
            Effect::ImeArea(r) => window.set_ime_area(r),
            Effect::Extension(request) => self.extensions.send(id, request),
            Effect::Update(request) => {
                if let Some((cause, exe)) = self.updates.retry(id, &request) {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.on_update(aster_core::update::UpdateEvent::Installing); }
                    self.prepare_restart_session(cause, exe);
                } else if !self.updates.submit(id, request) {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.on_update(aster_core::update::UpdateEvent::Failed(aster_core::update::error_off()));
                    }
                }
            }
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
}
