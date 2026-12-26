use super::*;

fn clear_on_connect(terminal: &aster_core::app::Shared, enabled: bool, waker: impl Waker) -> impl FnOnce() + Send + 'static {
    let screen = enabled.then(|| terminal.clone());
    move || {
        if let Some(screen) = screen {
            screen.lock().feed(b"\x1b[H\x1b[2J");
            waker.wake();
        }
    }
}

impl<P: Platform> Handler<P> {
    pub(super) fn export(&mut self, id: WindowId, pane: PaneId, save: impl FnOnce(&State<P>, aster_core::app::Shared, aster_core::app::Wake)) {
        let Some(state) = self.windows.get_mut(&id) else { return };
        let Some(terminal) = state.app.terminal(pane).cloned() else { return };
        if !self.exports.start(pane, state.flow.completion(), |wake| save(state, terminal, wake)) {
            state.app.extension_action(aster_core::extensions::Action::Notify(aster_core::i18n::t("Please wait…").into()));
        }
    }

    pub(super) fn queue_input(&mut self, id: WindowId, pane: PaneId, origin: Option<PaneId>, input: crate::session::SessionInput) -> bool {
        if let Some(session) = self.sessions.get(&(id, pane)) { return session.input(input); }
        let Some(pending) = self.local_spawns.pending((id, pane)) else { return false };
        pending.push(origin, input);
        true
    }

    pub(super) fn spawn(&mut self, id: WindowId, pane: PaneId, launch: aster_core::app::Launch, terminal: aster_core::app::Shared, reconnecting: bool) {
        let kind = launch.kind();
        let local = kind == ProfileKind::Local && launch.stream.is_none() && launch.delegation.is_none();
        terminal.lock().set_image_source(P::read_graphics_file, P::foreground_child, self.local_hostname.clone(), local, &launch.command);
        match kind {
            ProfileKind::Serial => {
                match crate::serial::Serial::new(launch.serial.as_deref().unwrap_or_default(), launch.stream) {
                    Ok(serial) => {
                        self.serials.insert((id, pane), serial);
                        self.start_serial(id, pane, terminal);
                    }
                    Err(error) => {
                        if let Some(state) = self.windows.get_mut(&id) {
                            state.app.spawn_failed(pane, &error);
                        }
                    }
                }
            }
            ProfileKind::Socket => {
                let connected = clear_on_connect(&terminal, launch.clear_after_connect == Some(true), self.waker.clone());
                let events = self.store_events.clone();
                let notice = crate::session::ConnectionNotice::default();
                let pending = notice.clone();
                let connected = move || { connected(); pending.connected(); events.post(StoreEvent::StreamConnected(id, pane)); };
                let stream = match crate::stream::Prepared::new(launch.stream.as_ref()) {
                    Ok(stream) => stream,
                    Err(error) => {
                        if let Some(state) = self.windows.get_mut(&id) { state.app.spawn_failed(pane, &error.to_string()); }
                        return;
                    }
                };
                let spawned = crate::net::connect(launch.socket.as_deref().unwrap_or_default(), launch.cols, launch.rows, launch.env.get("TERM").map(String::as_str), launch.stream.as_ref(), connected);
                let start = self.session_start(id, pane);
                if let Some(mut session) = self.try_session(start, stream.wrap(spawned), terminal, false) {
                    session.connection = Some(notice);
                    self.sessions.insert((id, pane), session);
                }
            }
            ProfileKind::Ssh if self.config.ssh.client == SshClient::Native || launch.ssh_options.as_ref().and_then(|o| o.files_only) == Some(true) => {
                let destination = launch.ssh.unwrap_or_default();
                let profile = launch.ssh_options.map(|o| *o).unwrap_or_default();
                let jump_profiles = if matches!(profile.proxy, Some(aster_core::profile::SshProxy::Jump { .. })) {
                    let profiles = self.windows.get(&id).map_or(&[][..], |state| state.app.profiles());
                    Arc::new(profiles.iter().filter(|p| p.ssh.is_some()).filter_map(|p| {
                        let p = aster_core::profile::effective(p, &self.config);
                        Some((p.id, (p.ssh?, p.ssh_options.unwrap_or_default())))
                    }).collect())
                } else { Default::default() };
                let profile_id = self.windows.get(&id).and_then(|s| s.app.pane_profile_id(pane)).unwrap_or(&destination).to_owned();
                let (lease, cancel) = crossbeam_channel::bounded(0);
                let events = self.store_events.clone();
                let lifetime = cancel.clone();
                let secrets = WindowSecrets::new(self.secrets.clone(), move |issue, reply| {
                    events.post(StoreEvent::VaultAccess(id, AccessPrompt { issue, reply, session: Some((pane, lifetime.clone())) }));
                }).until_closed(cancel);
                let options = crate::remote::Options {
                    profile_id, profile, jump_profiles,
                    cwd: launch.cwd,
                    clear_after_connect: launch.clear_after_connect.unwrap_or(self.config.ssh.clear_after_connect && !reconnecting),
                    x11_display: self.config.ssh.x11_display.clone(),
                    share: self.config.ssh.share_connections,
                    forward_agent: self.config.ssh.forward_agent,
                    verify_host_keys: self.config.ssh.verify_host_keys,
                    windows_agent: self.config.ssh.windows_agent,
                    agent_pipe: self.config.ssh.agent_pipe.clone(),
                    remember: self.config.ssh.remember_passwords,
                    secrets: Arc::new(secrets),
                };
                let (stream, worker) = match crate::remote::prepare(launch.stream.as_ref(), pane) {
                    Ok(workers) => workers,
                    Err(error) => {
                        if let Some(state) = self.windows.get_mut(&id) { state.app.spawn_failed(pane, &error.to_string()); }
                        return;
                    }
                };
                let remote = crate::remote::connect::<P>(&destination, launch.cols, launch.rows, launch.env.get("TERM").map(String::as_str), P::home_dir(), options);
                let (tx, waker) = (self.file_tx.clone(), self.waker.clone());
                let session_input = remote.control.input.clone();
                let mut start = self.session_start(id, pane);
                let (exit, exits) = crossbeam_channel::bounded(1);
                start.exits = exit;
                let mut pending = crate::remote::Pending::default();
                let owner = Arc::new(std::sync::atomic::AtomicU64::new(id));
                let current = owner.clone();
                worker.run(move || crate::remote::forward(remote.files, remote.events, exits, remote.tickets, |update| {
                    let Some(delivery) = pending.enqueue(update) else { return true };
                    let window = current.load(std::sync::atomic::Ordering::Acquire);
                    if tx.send((window, pane, session_input.clone(), delivery)).is_err() { return false; }
                    waker.wake_window(window);
                    true
                }));
                if let Some(mut session) = self.try_session(start, stream.wrap(remote.spawned), terminal, false) {
                    self.remotes.insert((id, pane), remote.control);
                    session.file_owner = Some(owner);
                    session.access_lease = Some(lease);
                    self.sessions.insert((id, pane), session);
                }
            }
            ProfileKind::Ssh | ProfileKind::Local | ProfileKind::Layout => {
                let clear = launch.delegation.is_none() && launch.ssh.is_none() && launch.clear_after_connect == Some(true);
                let hosted = launch.delegation.is_none() && !launch.private && self.config.terminal.persistent_sessions && launch.local_environment.is_some() && !launch.elevated && !capturing();
                let managed = self.windows.get_mut(&id).and_then(|state| state.app.take_managed_resume(pane));
                let app = self.windows.get(&id).map(|state| &state.app);
                if let Some(error) = app.and_then(|app| app.system_ssh_proxy_error(pane)) {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.spawn_failed(pane, error);
                    }
                    return;
                }
                let previous = app.and_then(|app| app.pane_host_id(pane));
                let profile_id = app.and_then(|app| app.pane_profile_id(pane)).map(str::to_owned);
                let title = app.and_then(|app| app.pane_profile_name(pane)).unwrap_or(&launch.command).to_owned();
                let req = SpawnRequest {
                    system_console: !self.config.terminal.bundled_console,
                    command: launch.command,
                    args: launch.args,
                    cwd: launch.cwd.map(PathBuf::from),
                    env: launch.env.into_iter().collect(),
                    local_environment: launch.local_environment,
                    cols: launch.cols,
                    rows: launch.rows,
                };
                let request = crate::local_spawn::Request { key: (id, pane), request: req, terminal, delegation: launch.delegation, stream: launch.stream, elevated: launch.elevated, clear, hosted, previous, title, profile_id, managed };
                let waker = self.waker.clone();
                if let Err(error) = self.local_spawns.launch::<P>(request, move || waker.wake()) {
                    tracing::error!("local spawn worker: {error}");
                    if let Some(s) = self.windows.get_mut(&id) {
                        s.app.spawn_failed(pane, &error.to_string());
                    }
                }
            }
        }
    }

    pub(super) fn stop_session(&mut self, window: WindowId, pane: PaneId, host_id: Option<u64>, detach: bool) {
        self.scans.cancel((window, pane));
        self.tasks.close(pane);
        self.notifications.forget(pane);
        if let Some(session) = self.sessions.remove(&(window, pane)) {
            let mut session = session;
            session.access_lease.take();
            self.relocate_access(window, pane, None);
            self.local_spawns.stop(session, detach);
        } else if let Some(host_id) = host_id.filter(|_| !detach) {
            self.local_spawns.kill_detached::<P>(host_id);
        }
    }

    pub(super) fn start_serial(&mut self, window: WindowId, pane: PaneId, terminal: aster_core::app::Shared) {
        let start = self.session_start(window, pane);
        let wake = start.flow.completion();
        let screen = terminal.clone();
        let connected = clear_on_connect(&terminal, self.windows.get(&window).is_some_and(|state| state.app.pane_clears_after_connect(pane)), self.waker.clone());
        let serial = self.serials.get_mut(&(window, pane)).expect("serial session");
        let events = self.store_events.clone();
        let notice = crate::session::ConnectionNotice::default();
        let pending = notice.clone();
        let connected = move || { connected(); pending.connected(); events.post(StoreEvent::StreamConnected(window, pane)); };
        let events = self.store_events.clone();
        let confirmed = move |baud| events.post(StoreEvent::SerialSpeed(window, pane, baud));
        let spawned = match serial.connect(connected, confirmed, move |message| {
            let clean: String = message.chars().filter(|c| !c.is_control()).collect();
            screen.lock().feed(format!("\r\n\x1b[2m[{clean}]\x1b[0m\r\n").as_bytes());
            wake();
        }) {
            Ok(spawned) => spawned,
            Err(error) => {
                self.serials.remove(&(window, pane));
                if let Some(state) = self.windows.get_mut(&window) { state.app.spawn_failed(pane, &error.to_string()); }
                return;
            }
        };
        if let Some(mut session) = self.try_session(start, spawned, terminal, false) {
            session.connection = Some(notice);
            self.sessions.insert((window, pane), session);
        }
    }

    pub(super) fn pane_owner(&self, original: WindowId, pane: PaneId) -> WindowId {
        if self.windows.get(&original).is_some_and(|s| s.app.terminal(pane).is_some()) { return original; }
        self.windows.iter().find(|(_, s)| s.app.terminal(pane).is_some()).map_or(original, |(&id, _)| id)
    }

    pub(super) fn move_window_pane(&mut self, from: WindowId, to: WindowId, pane: PaneId) -> bool {
        if from == to { return false; }
        let [Some(source), Some(target)] = self.windows.get_disjoint_mut([&from, &to]) else { return false };
        if !source.app.move_live_pane(pane, &mut target.app) { return false; }
        self.command_routes.moved(from, to);
        source.views.moved(&mut target.views, pane);
        let old = (from, pane);
        self.scans.cancel(old);
        let new = (to, pane);
        if let Some(raw) = source.output.remove(&pane) { target.output.insert(pane, raw); }
        if let Some(session) = self.sessions.remove(&old) {
            if let Some(owner) = &session.file_owner { owner.store(to, std::sync::atomic::Ordering::Release); }
            session.move_output(target.flow.clone());
            self.sessions.insert(new, session);
        }
        if let Some(mut input) = self.remotes.remove(&old) {
            input.cancel_preview();
            self.remotes.insert(new, input);
        }
        if let Some(serial) = self.serials.remove(&old) { self.serials.insert(new, serial); }
        self.local_spawns.move_pending(old, new);
        target.activate_after_move = true;
        self.relocate_access(from, pane, Some(to));
        self.waker.wake();
        true
    }

    fn try_session(&mut self, start: crate::session::Start, spawned: aster_platform::Spawned, terminal: aster_core::app::Shared, reattached: bool) -> Option<Session> {
        let (window, pane) = (start.window, start.pane);
        if let Some(state) = self.windows.get_mut(&window) {
            let waker = self.waker.clone();
            crate::stream::watch_login(&mut state.app, pane, &*spawned.pty, move || waker.wake());
        }
        match Session::try_start(start, spawned, terminal.clone()) {
            Ok(session) => Some(session),
            Err((error, spawned)) => {
                self.local_spawns.rollback(*spawned, reattached);
                self.extensions.watch(pane, None);
                self.remotes.remove(&(window, pane));
                self.serials.remove(&(window, pane));
                terminal.lock().set_image_shell_pid(0);
                if let Some(state) = self.windows.get_mut(&window) {
                    if !reattached { state.app.set_pane_host_id(pane, None); }
                    state.app.spawn_failed(pane, &error.to_string());
                }
                None
            }
        }
    }

    fn session_start(&mut self, window: WindowId, pane: PaneId) -> crate::session::Start {
        let dir = self.config_dir();
        let state = self.windows.get_mut(&window).expect("session window");
        let raw_output = state.output.entry(pane).or_default().clone();
        self.extensions.watch(pane, state.app.pane_allows_output_stream(pane).then(|| raw_output.reader()));
        let events = self.store_events.clone();
        let log = crate::session_log::Log::for_pane(pane, dir, Arc::new(move |serial, active, error| {
            events.post(StoreEvent::SessionLog(window, pane, serial, active, error));
        }));
        crate::session::Start { log, log_job: state.app.take_initial_log_job(pane), flow: state.flow.clone(), raw_output,
            window, pane, downloads: self.downloads.clone(), exits: self.exit_tx.clone(), notes: self.note_tx.clone() }
    }

    pub(super) fn start_suggestion(&mut self) {
        let Some((job, stopped)) = self.tasks.suggestions.next() else { return };
        let crate::latest::Job { window, pane, request: seq, data: (generation, word) } = job;
        self.store_events.request("aster-executable", word, move |word| {
            let name = crate::executable_names::find(&word).filter(|_| !stopped.load(std::sync::atomic::Ordering::Acquire));
            StoreEvent::Executable(window, pane, generation, seq, name)
        }, |_, _| StoreEvent::Executable(window, pane, generation, seq, None));
    }

    pub(super) fn start_status_checks(&mut self) {
        while let Some((job, stopped)) = self.tasks.status.next() {
            let crate::latest::Job { window, pane, request, data: dir } = job;
            self.store_events.request("aster-git", dir,
                move |dir| StoreEvent::GitStatus(window, pane, request, crate::git_info::read::<P>(&dir, stopped)),
                |_, _| StoreEvent::GitStatus(window, pane, request, None));
        }
    }

    pub(super) fn drain_local_spawns(&mut self) {
        while let Some(mut ready) = self.local_spawns.next() {
            let (id, pane) = ready.key;
            let id = self.pane_owner(id, pane);
            let Some(mut pending) = ready.claim(&mut self.local_spawns, id) else { continue };
            let Some(state) = self.windows.get_mut(&id) else { continue };
            if state.app.terminal(pane).is_none() {
                continue;
            }
            let reattached = ready.replay.is_some();
            state.app.finish_pane_restore(pane, reattached);
            if let Some(text) = ready.notice.take() { state.app.extension_action(aster_core::extensions::Action::Notify(text)); }
            match ready.take() {
                Ok(spawned) => {
                    ready.terminal.lock().set_image_shell_pid(spawned.pty.pid());
                    let hosted = spawned.pty.host_session_id();
                    if !reattached { state.app.set_pane_host_id(pane, hosted); }
                    if let Some(dir) = ready.missing_folder.take() { state.app.start_folder_missing(pane, &dir); }
                    let mut repaint_at = None;
                    if let Some((replay, size)) = ready.replay.take() {
                        if replay.mode().contains(aster_vt::TermMode::ALT_SCREEN) { repaint_at = Some(size); }
                        ready.terminal.lock().replace_with_replay(replay);
                    } else {
                        clear_on_connect(&ready.terminal, ready.clear, self.waker.clone())();
                    }
                    let start = self.session_start(id, pane);
                    let Some(session) = self.try_session(start, spawned, ready.terminal.clone(), reattached) else { continue };
                    if let Some(host) = hosted.filter(|_| reattached) {
                        for (&window, state) in &mut self.windows {
                            crate::local_spawn::claim_host(&mut state.app, (window == id).then_some(pane), host);
                        }
                    }
                    if let Some((cols, rows)) = pending.size.or(hosted.map(|_| ready.size)) {
                        if repaint_at == Some((cols, rows)) { session.pty.force_resize(cols, rows); }
                        else { session.pty.resize(cols, rows); }
                    }
                    if let Some(state) = self.windows.get_mut(&id) { state.app.set_pane_pid(pane, session.pty.pid()); }
                    for input in pending.drain_input() {
                        session.input(input);
                    }
                    self.sessions.insert((id, pane), session);
                }
                Err(error) => {
                    state.app.set_pane_host_id(pane, None);
                    tracing::error!("local shell: {error}");
                    state.app.spawn_failed(pane, &error.localized());
                }
            }
        }
    }

    pub(super) fn drain_exits(&mut self) {
        self.drain_local_spawns();
        while let Ok((wid, pane, session, note)) = self.note_rx.try_recv() {
            let wid = self.pane_owner(wid, pane);
            if self.sessions.get(&(wid, pane)).is_none_or(|current| current.id() != session) { continue; }
            if let Some(s) = self.windows.get_mut(&wid) {
                let note = match note {
                    crate::session::SessionEvent::Transfer(note) => note,
                    crate::session::SessionEvent::InputFailed(kind) => {
                        use aster_core::i18n::{t, tf};
                        let target = t("Input mode");
                        let message = match kind {
                            std::io::ErrorKind::PermissionDenied => tf("{target}: permission denied", &[("target", target)]),
                            _ => format!("{target} · {}", t("Disconnected")),
                        };
                        s.app.extension_action(aster_core::extensions::Action::Notify(message.clone()));
                        if let Some(terminal) = s.app.terminal(pane) {
                            terminal.lock().feed(format!("\r\n\x1b[0;2m[{message}]\x1b[0m\r\n").as_bytes());
                        }
                        continue;
                    }
                };
                let state = match note {
                    crate::zmodem::Note::AwaitingFiles => aster_core::app::PaneTransfer::AwaitingFiles,
                    crate::zmodem::Note::Incoming => aster_core::app::PaneTransfer::Incoming,
                    crate::zmodem::Note::Running => aster_core::app::PaneTransfer::Running,
                    crate::zmodem::Note::Ended => aster_core::app::PaneTransfer::None,
                };
                s.app.transfer_offered(pane, state);
            }
        }
        for _ in 0..self.file_rx.len() {
            let Ok((original, pane, source, delivery)) = self.file_rx.try_recv() else { break };
            let wid = self.pane_owner(original, pane);
            if wid != original { self.waker.wake_window(wid); }
            let (reply, _lease) = match delivery.take() {
                crate::remote::Update::Exit(exit) => {
                    let _ = self.exit_tx.send(exit);
                    continue;
                }
                crate::remote::Update::Event(event) => {
                    if self.remotes.get(&(wid, pane)).is_some_and(|remote| remote.input.same_channel(&source)) {
                        if let Some(state) = self.windows.get_mut(&wid) { state.app.ssh_event(pane, event); }
                    }
                    continue;
                }
                crate::remote::Update::File(reply) => (reply, None),
                crate::remote::Update::Read(answer) => answer.take(),
            };
            let remote = self.remotes.get(&(wid, pane));
            let destination = crate::remote::reply_window(wid, remote.map(|r| &r.input), &source, &reply, |target| {
                let owner = self.pane_owner(wid, target);
                self.windows.get(&owner)?.app.terminal(target).map(|_| owner)
            });
            if let Some(id) = destination.filter(|&id| id != wid) { self.waker.wake_window(id); }
            if let Some(state) = destination.and_then(|id| self.windows.get_mut(&id)) {
                if let aster_core::files::FileReply::Editing { id, local } = reply {
                    let previous = state.app.take_effects();
                    if !previous.is_empty() { state.queued.push_back((previous, None)); }
                    state.app.files_reply(pane, aster_core::files::FileReply::Editing { id, local: local.clone() });
                    let mut effects = state.app.take_effects();
                    if let Some(remote) = remote {
                        remote.hand_over::<P>(id, local, &self.config.terminal.file_editor, &mut effects, self.store_events.edit_reply(wid));
                    }
                    if !effects.is_empty() { state.queued.push_back((effects, None)); }
                } else {
                    state.app.files_reply(pane, reply);
                }
            }
        }
        while let Ok((wid, pane, session, code)) = self.exits.try_recv() {
            let wid = self.pane_owner(wid, pane);
            let Some(current) = self.sessions.get(&(wid, pane)) else { continue };
            if !self.tasks.exit(pane, Some(current.id()), session) { continue; }
            self.scans.cancel((wid, pane));
            if current.connection.as_ref().is_some_and(crate::session::ConnectionNotice::take) {
                if let Some(state) = self.windows.get_mut(&wid) { state.app.group_result(pane, true); }
            }
            if let Some(host) = current.pty.lost_host_session() {
                if let Some(session) = self.sessions.remove(&(wid, pane)) { session.abandon_transfer(); }
                if let Some(state) = self.windows.get_mut(&wid) {
                    use aster_core::i18n::t;
                    state.app.spawn_failed(pane, &format!("{} #{host} · {} → {} → {}", t("Disconnected"), t("Sessions"), t("Detached shells"), t("Resume")));
                }
                continue;
            }
            if let Some(state) = self.windows.get_mut(&wid) {
                state.app.set_pane_host_id(pane, None);
                if let Some(message) = self.serials.get(&(wid, pane)).and_then(crate::serial::Serial::take_overrun) {
                    state.app.extension_action(aster_core::extensions::Action::Notify(message));
                }
            }
            use aster_core::profile::OnExit;
            let policy = self.windows.get(&wid).and_then(|s| s.app.pane_exit_policy(pane));
            let manual_retry = matches!(policy, Some(OnExit::Auto | OnExit::Inherit)) && self.serials.get_mut(&(wid, pane)).is_some_and(|s| s.disconnected(code));
            if let Some(session) = self.sessions.remove(&(wid, pane)).filter(|_| manual_retry || policy == Some(OnExit::Reconnect)) {
                session.abandon_transfer();
            }
            self.remotes.remove(&(wid, pane));
            self.relocate_access(wid, pane, None);
            if manual_retry {
                if let Some(state) = self.windows.get_mut(&wid) {
                    crate::serial::prepare_retry_prompt(&mut state.app, pane);
                }
                continue;
            }
            self.serials.remove(&(wid, pane));
            if let Some(s) = self.windows.get_mut(&wid) {
                s.app.exited(pane, code);
            }
        }
    }
}
