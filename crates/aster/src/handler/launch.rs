use super::*;

pub(super) fn cli_input(app: &mut App, pane: PaneId, payload: String, ready: bool) -> Result<Vec<Effect>, String> {
    if !ready { return Err("pane does not accept input".into()); }
    app.cli_send(pane, payload);
    Ok(app.take_effects())
}

pub(super) fn initialize_tabs(app: &mut App, saved: Option<WindowState>, first: bool, command: Option<&crate::cli::Command>) {
    use crate::cli::Command;
    let restored = saved.is_some_and(|state| app.restore(&state));
    let open_default = match command {
        Some(Command::Paste { .. } | Command::PastePath { .. }) => app.tab_count() == 0,
        Some(Command::Window | Command::Hidden) | None => !restored && (!first || app.config().terminal.open_on_start),
        _ => false,
    };
    if open_default {
        app.open_default_tab();
    }
}

pub(super) fn defer_forward(queue: &mut Vec<String>, request: crate::cli::Request, print_id: bool) -> Result<String, String> {
    use crate::cli::Command;
    if print_id || matches!(request.command, Command::Profile { .. } | Command::Run { .. }) {
        return Err("configuration is locked".into());
    }
    queue.push(request.encode());
    Ok(String::new())
}

pub(super) fn launch_pane(app: &mut App, command: crate::cli::Command, cwd: Option<String>, require_id: bool) -> Result<Option<PaneId>, String> {
    use crate::cli::Command;
    let previous = app.cli_focused_id();
    match command {
        Command::Profile { name } => {
            use aster_core::session::ProfileLayout;
            let deferred = app.find_profile(&name).and_then(|profile| profile.layout).as_ref().is_some_and(ProfileLayout::deferred);
            if deferred && require_id { return Err("no pane opened".into()); }
            if !app.open_named_profile(&name) { return Err("unknown profile or invalid launch".into()); }
            if deferred { return Ok(None); }
        }
        Command::Run { command, dir, pause } if !command.is_empty() => app.run_task(&command, dir.or(cwd), pause),
        _ => return Err("unknown profile or invalid launch".into()),
    }
    app.cli_focused_id().filter(|pane| Some(*pane) != previous).map(Some).ok_or_else(|| "no pane opened".into())
}

fn serve_request(app: &mut App, request: crate::cli::Request) -> bool {
    use crate::cli::Command;
    match request.command {
        Command::Window => return false,
        Command::Hidden | Command::InstallationQuit => return true,
        Command::RecordVtFixture => app.open_fixture_recording_tab(),
        Command::View { path } => app.request_file_view(path.into()),
        Command::Open { dir } => app.open_folder(dir),
        Command::Run { command, dir, pause } => app.run_task(&command, dir.or(request.cwd), pause),
        Command::DelegatedConsole { token } => app.open_delegated_console(token),
        Command::Profile { name } => {
            app.open_named_profile(&name);
        }
        Command::RecentProfile { number } => { app.open_recent_profile(number); }
        Command::QuickConnect { provider, query } => { app.cli_quick_connect(provider, &query); }
        Command::Paste { text } => app.paste(text),
        Command::PastePath { path } => app.paste_path(&path),
    }
    true
}

pub(super) fn populate_window(app: &mut App, saved: Option<WindowState>, first: bool, request: Option<crate::cli::Request>, first_run: bool, queued: QueuedLaunch) {
    if let Some(crate::cli::Request { command: crate::cli::Command::DelegatedConsole { token }, .. }) = request {
        app.start_delegated_window(token);
        return;
    }
    let normal = matches!(queued, QueuedLaunch::None);
    match queued {
        QueuedLaunch::None => initialize_tabs(app, saved, first, request.as_ref().map(|r| &r.command)),
        QueuedLaunch::OpensTab => { if let Some(state) = saved { app.restore(&state); } }
        QueuedLaunch::Paste { request, deadline, message } => {
            initialize_tabs(app, saved, first, Some(&request.command));
            let result = if crate::cli::now_ms() >= deadline {
                Err("launch request expired".into())
            } else if !app.startup_paste_ready() {
                Err("no pane available for paste".into())
            } else {
                serve_request(app, request);
                Ok(String::new())
            };
            let _ = message.reply.send(result);
        }
    }
    if first_run {
        if app.tab_count() == 0 && normal && request.is_none() { app.open_default_tab(); }
        app.open_welcome();
    }
    if first && !crate::update::restarted() {
        app.check_updates_on_start();
    }
    if let Some(request) = request {
        if matches!(request.command, crate::cli::Command::Paste { .. } | crate::cli::Command::PastePath { .. }) && !app.startup_paste_ready() {
            tracing::warn!("no pane available for startup paste");
            return;
        }
        serve_request(app, request);
    }
}

impl<P: Platform> Handler<P> {
    pub fn set_queries(&mut self, queries: std::sync::mpsc::Receiver<aster_platform::instance::Query>) { self.queries = Some(queries); }

    pub fn set_instance(&mut self, requests: Option<aster_platform::instance::LaunchInbox>, delegated_requests: Option<aster_platform::instance::LaunchInbox>, startup: Option<crate::cli::Request>) {
        self.launches.inboxes = requests.into_iter().chain(delegated_requests).collect();
        if self.config_startup == ConfigStartup::Prompt {
            if let Some(request) = startup.as_ref() { self.claim_delegation(&request.command); }
        }
        self.launches.startup = startup;
    }

    fn claim_delegation(&mut self, command: &crate::cli::Command) {
        if let crate::cli::Command::DelegatedConsole { token } = command {
            if let Err(error) = self.local_spawns.claim_delegation::<P>(token) {
                tracing::warn!("console attachment before config unlock: {error}");
            }
        }
    }

    pub(super) fn control(&mut self, command: crate::cli_control::Control, require_id: bool, reply: &mut Option<InputReply>) -> Result<String, String> {
        use crate::cli_control::Control;
        let id = if let Some((target, tab)) = command.target() {
            let mut candidates = self.windows.iter().filter(|(id, state)| target.window.is_none_or(|w| w == **id) && state.app.cli_target(target.id, tab));
            let (id, _) = candidates.next().ok_or("target not found")?;
            if candidates.next().is_some() { return Err("ambiguous target, use WINDOW:ID".into()); }
            *id
        } else { self.request_target().ok_or("no window is open")? };
        let state = self.windows.get_mut(&id).ok_or("window closed")?;
        let app = &mut state.app;
        let opened = match command {
            Control::Send { target, text, enter, force } => {
                if !app.cli_writable(target.id) || self.sessions.get(&(id, target.id)).is_some_and(|session| !session.accepts_input()) { return Err("pane does not accept input".into()); }
                let mut payload = text.replace("\r\n", "\r").replace('\n', "\r");
                if app.cli_send_policy(target.id, force).ok_or("private input requires --force")? {
                    if !self.sessions.get(&(id, target.id)).is_some_and(|s| s.type_secret(payload, enter)) {
                        return Err("protected input is unavailable for this pane".into());
                    }
                } else {
                    if enter { payload.push('\r'); }
                    let previous = app.take_effects();
                    if !previous.is_empty() { state.queued.push_back((previous, None)); }
                    let ready = self.sessions.contains_key(&(id, target.id)) || self.local_spawns.pending((id, target.id)).is_some();
                    let effects = cli_input(app, target.id, payload, ready)?;
                    state.queued.push_back((effects, reply.take()));
                }
                None
            }
            Control::Focus { target } => {
                if !app.cli_focus(target.id) { return Err("pane not found".into()); }
                state.activate_after_move = true;
                None
            }
            Control::Close { target } => { app.cli_close(target.id); None }
            Control::Split { target, down, profile, command } => Some(app.cli_split(target.id, down, profile.as_deref(), &command).ok_or("cannot split pane with this profile or command")?),
            Control::Rename { target, title } => {
                if title.chars().any(char::is_control) { return Err("invalid tab title".into()); }
                app.cli_tab_label(target.id, &title, false);
                None
            }
            Control::Color { target, color } => {
                if color.as_ref().is_some_and(|s| !crate::cli_control::valid_color(s)) { return Err("invalid tab color".into()); }
                app.cli_tab_label(target.id, color.as_deref().unwrap_or_default(), true);
                None
            }
            Control::Action { id } => {
                app.run(aster_core::keymap::Action::named(&id).ok_or("unknown action id")?);
                None
            }
            Control::Launch { command, cwd } => {
                let pane = launch_pane(app, command, cwd, require_id)?;
                state.activate_after_move = true;
                pane
            }
        };
        self.waker.wake();
        Ok(opened.map(|pane| format!("{id}:{pane}")).unwrap_or_default())
    }

    pub(super) fn drain_queries(&mut self, window: Option<&Win<P>>) {
        use crate::cli::Query;
        let clean = |text: &str| text.replace(['\n', '\r', '\t'], " ");
        let mut queries = std::mem::take(&mut self.waiting_queries);
        queries.extend(self.queries.iter().flat_map(|rx| rx.try_iter()));
        for message in queries {
            let target = self.request_target().and_then(|id| self.windows.get(&id));
            let query = serde_json::from_str::<Query>(&message.request);
            if self.exit_started() || !self.phase.running() {
                continue;
            }
            let result = match query {
                Ok(Query::Forward { request, print_id, deadline }) => {
                    use crate::cli::Command;
                    if crate::cli::now_ms() >= deadline || matches!(request.command, Command::InstallationQuit | Command::DelegatedConsole { .. }) {
                        continue;
                    }
                    if request.command != Command::Hidden {
                        let Some(window) = window else {
                            self.waiting_queries.push(message);
                            continue;
                        };
                        if self.config_startup == ConfigStartup::Prompt {
                            let _ = message.reply.send(defer_forward(&mut self.launches.deferred, request, print_id));
                            continue;
                        } else if print_id || matches!(request.command, Command::Profile { .. } | Command::Run { .. }) {
                            let result = self.control(crate::cli_control::Control::Launch { command: request.command, cwd: request.cwd }, print_id, &mut None);
                            if result.is_ok() && !print_id {
                                self.quake_visibility(window, true);
                                window.request_redraw();
                            }
                            let _ = message.reply.send(result.map(|id| if print_id { id } else { String::new() }));
                            continue;
                        } else {
                            self.dispatch_launch(window, request, Some(message));
                            continue;
                        }
                    }
                    Ok(String::new())
                }
                Ok(_) if self.config_startup == ConfigStartup::Prompt => Err("configuration is locked".into()),
                Ok(Query::Control(crate::cli_control::Control::Launch { .. })) if target.is_none() => {
                    self.waiting_queries.push(message);
                    continue;
                }
                Ok(Query::Control(crate::cli_control::Control::Action { id })) if target.is_none() && id == "toggle-window" => {
                    self.launches.startup.get_or_insert(crate::cli::Request { cwd: None, command: crate::cli::Command::Window });
                    Ok(String::new())
                }
                Ok(Query::Control(command)) => {
                    let mut reply = Some(message.reply);
                    let result = self.control(command, true, &mut reply);
                    if let Some(reply) = reply { let _ = reply.send(result); }
                    continue;
                }
                Ok(Query::Recent) => Ok(target.map_or_else(String::new, |s| s.app.cli_recent().into_iter().enumerate()
                    .map(|(i, p)| format!("{}\t{}", i + 1, clean(&p.name))).collect::<Vec<_>>().join("\n"))),
                Ok(query) => {
                    let mut panes: Vec<_> = self.windows.iter().flat_map(|(&w, s)| s.app.cli_panes().into_iter().map(move |p| (w, p))).collect();
                    panes.sort_by_key(|(w, p)| (*w, p.id));
                    let reply = message.reply.clone();
                    let job = std::thread::Builder::new().name("aster-pane-query".into()).spawn(move || {
                        let result = match query {
                            Query::PaneList => Ok(panes.into_iter().map(|(w, p)| format!("{w}:{}\t{w}\t{}\t{}\t{}", p.id, clean(&p.title), clean(&p.profile), clean(&p.folder(crate::process_folder::current::<P>)))).collect::<Vec<_>>().join("\n")),
                            Query::PaneListJson => {
                                let rows: Vec<_> = panes.into_iter().map(|(w, p)| p.json(w, crate::process_folder::current::<P>)).collect();
                                serde_json::to_string(&rows).map_err(|e| e.to_string())
                            }
                            Query::PaneText { window, pane, lines, raw } => {
                                let mut matching = panes.into_iter().filter(|(w, p)| window.is_none_or(|id| id == *w) && p.id == pane);
                                match (matching.next(), matching.next()) {
                                    (Some((_, p)), None) => Ok(if raw { p.raw_text(lines) } else { p.text(lines) }),
                                    (None, _) => Err("pane not found".into()),
                                    _ => Err("ambiguous pane id, use WINDOW:PANE from pane list".into()),
                                }
                            }
                            Query::Recent | Query::Control(_) | Query::Forward { .. } => unreachable!(),
                        };
                        let _ = reply.send(result);
                    });
                    match job { Ok(_) => continue, Err(error) => Err(error.to_string()) }
                }
                Err(e) => Err(e.to_string()),
            };
            let _ = message.reply.send(result);
        }
    }

    pub(super) fn drain_requests(&mut self, window: &Win<P>) {
        if self.request_target() != Some(window.id()) {
            return;
        }
        if self.launches.collect() == Admission::Quit {
            self.quit_for_installation();
            return;
        }
        self.drain_queries(Some(window));
        if self.exit_started() || !self.phase.running() { return; }
        let incoming = std::mem::take(&mut self.launches.deferred);
        if self.config_startup == ConfigStartup::Prompt {
            for text in &incoming {
                if let Some(request) = crate::cli::Request::decode(text) { self.claim_delegation(&request.command); }
            }
            self.launches.deferred = incoming;
            return;
        }
        for text in incoming {
            let Some(request) = crate::cli::Request::decode(&text).filter(|r| r.command != crate::cli::Command::Hidden) else { continue };
            self.dispatch_launch(window, request, None);
        }
    }

    fn dispatch_launch(&mut self, window: &Win<P>, request: crate::cli::Request, reply: Option<aster_platform::instance::Query>) {
        if self.windows.get_mut(&window.id()).is_some_and(|s| serve_request(&mut s.app, request)) {
            if let Some(message) = reply { let _ = message.reply.send(Ok(String::new())); }
        } else {
            let dark = self.windows.get(&window.id()).is_none_or(|s| s.app.is_dark());
            let id = self.window_content.add(window.id(), reply.map_or(WindowContent::Default, WindowContent::Forwarded));
            window.open_window_for(id, WindowOptions { frame: self.config.appearance.window_frame, title: "Aster".into(), placement: None, dark, visible: true });
        }
        self.quake_visibility(window, true);
        window.request_redraw();
    }

    fn exit_started(&self) -> bool { self.exiting || !self.windows.is_empty() && !self.windows_open() }

    pub(super) fn stop_forwarding(&mut self) {
        self.queries = None;
        self.launches = LaunchQueue::default();
        self.waiting_queries.clear();
        self.window_content.cancel(&mut self.pending);
    }

    pub(super) fn quit_for_installation(&mut self) {
        if self.windows.values_mut().any(|state| !state.app.confirm_settings_saved()) {
            self.launches.deferred.retain(|text| text != aster_platform::INSTALLATION_QUIT);
            self.launches.startup.take_if(|request| request.command == crate::cli::Command::InstallationQuit);
            self.launches.resume();
            self.waker.wake();
            return;
        }
        self.stop_forwarding();
        self.begin_closing(|_| true);
        self.phase = Phase::Uninstalling;
        self.waker.wake();
    }

    pub(super) fn reject_open(&mut self, job: crate::window_requests::Request) {
        let source = job.reject(&mut self.pending);
        if let Some(state) = self.windows.get_mut(&source) {
            state.app.pane_move_failed();
            self.waker.wake_window(source);
        }
    }

    pub(super) fn open_pending_windows(&mut self, window: &Win<P>, dark: bool, visible: bool) {
        for saved in std::mem::take(&mut self.pending) {
            let id = self.window_content.add(window.id(), WindowContent::Restore(Box::new(saved)));
            window.open_window_for(id, WindowOptions { frame: self.config.appearance.window_frame, title: "Aster".into(), placement: None, dark, visible });
        }
    }
}
