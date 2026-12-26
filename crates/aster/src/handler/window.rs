use super::*;

impl<P: Platform> WindowHandler<P::Windows> for Handler<P> {
    fn notification_window(&mut self, original: WindowId, target: aster_core::notifications::Target, consume: bool) -> Option<WindowId> {
        self.notifications.resolve(original, target, consume, |pane| {
            self.windows.iter().find_map(|(&id, state)| state.app.terminal(pane).map(|_| id))
        }, |key| {
            self.windows.iter().find_map(|(&id, state)| state.app.cli_target(key, true).then_some(id))
        })
    }

    fn tray_enabled(&self) -> bool {
        self.config.appearance.tray && !self.restarting && !self.installation_quit
    }

    fn confirming_close(&self, window: &Win<P>) -> bool {
        self.windows.get(&window.id()).is_some_and(|s| s.app.close_confirm().is_some())
    }

    fn quitting(&mut self, quitting: bool) {
        if quitting && !self.closing_session {
            self.save_session();
        }
        if !quitting && !self.windows.is_empty() { self.final_save = None; }
        self.closing_session = quitting;
    }

    fn take_session_save(&mut self) -> Option<std::sync::mpsc::Receiver<()>> { self.session_save.take() }

    fn background_woken(&mut self) -> bool {
        self.drain_queries(None);
        self.drain_exits();
        self.drain_store();
        self.drain_updates();
        if self.launches.collect() == Admission::Quit {
            self.quit_for_installation();
            return false;
        }
        if self.restarting || self.restart_preparing || self.installation_quit { return false; }
        self.launches.queue_background() || !self.waiting_queries.is_empty() || self.launches.startup.as_ref().is_some_and(|r| r.command == crate::cli::Command::Window)
    }

    fn background_hotkey(&self) -> Option<(aster_core::input::Key, aster_core::input::Mods)> {
        Chord::parse(&self.config.appearance.global_hotkey).map(|chord| (chord.key, chord.mods))
    }

    fn created(&mut self, window: &Win<P>, restored: bool) -> StartState {
        self.created_for(window, restored, None)
    }

    fn open_failed(&mut self, request: Option<aster_platform::OpenId>) {
        if let Some(id) = request {
            if let Some(job) = self.window_content.take(id) { self.reject_open(job); }
        } else if self.windows.is_empty() {
            self.launches.startup = None;
            self.waiting_queries.drain(..).for_each(crate::window_requests::fail_query);
        }
    }

    fn created_for(&mut self, window: &Win<P>, restored: bool, request: Option<aster_platform::OpenId>) -> StartState {
        let job = request.and_then(|id| self.window_content.take(id));
        if request.is_some() && (job.is_none() || self.config_startup == ConfigStartup::Prompt) {
            if let Some(job) = job { self.reject_open(job); }
            window.close();
            return StartState::Normal;
        }
        let mut text = match P::text() {
            Ok(t) => t,
            Err(e) => {
                tracing::error!("text backend: {e}");
                if let Some(job) = job { self.reject_open(job); } else { self.open_failed(None); }
                window.close();
                return StartState::Normal;
            }
        };
        let flow = crate::session::OutputFlow::for_window(window.id(), self.waker.clone());
        text.set_font_waker(flow.wake.clone());
        let mut app = self.new_app(window, flow.wake.clone());
        let first = self.windows.is_empty();
        let warn = first && self.geometry_window.is_none();
        if first { self.geometry_window = Some(window.id()); }
        if warn {
            if let Some(text) = self.session_destination.as_ref().and_then(|d| d.warning()) {
                app.warn_session_recovery(text);
            }
        }
        let mut hidden = false;
        let mut pane_move = None;
        let mut launch = None;
        if first && job.is_none() && self.waiting_queries.first().is_some_and(|q| matches!(serde_json::from_str(&q.request),
            Ok(crate::cli::Query::Forward { request: crate::cli::Request { command: crate::cli::Command::Window, .. }, .. }))) {
            launch = Some(self.waiting_queries.remove(0));
        }
        if self.config_startup == ConfigStartup::Prompt {
            app.prompt_config_unlock();
            if !self.waiting_queries.is_empty() { self.waker.wake(); }
        } else {
            let (saved, request) = if first && job.is_none() { self.take_window_startup() } else { (None, None) };
            hidden = request.as_ref().is_some_and(|r| r.command == crate::cli::Command::Hidden);
            let content = job.map(|job| job.content);
            match content {
                Some(WindowContent::Forwarded(message)) => {
                    populate_window(&mut app, saved, first, request, std::mem::take(&mut self.first_run), QueuedLaunch::None);
                    launch = Some(message);
                }
                Some(WindowContent::Restore(saved)) => populate_window(&mut app, Some(*saved), false, None, false, QueuedLaunch::None),
                Some(WindowContent::Pane(source, pane)) => pane_move = Some((source, pane)),
                Some(WindowContent::Profile(profile)) => app.open_tab(*profile),
                Some(WindowContent::Snapshot(name, window)) => app.open_snapshot_tabs(&name, window.tabs),
                _ => {
                    let queued = if first && launch.is_none() { QueuedLaunch::take(&mut self.waiting_queries, request.as_ref()) } else { QueuedLaunch::None };
                    populate_window(&mut app, saved, first, request, std::mem::take(&mut self.first_run), queued);
                }
            }
        }
        if let Some(notice) = self.crash.take() { app.crash_notice(notice.report, notice.offer_safe_mode); }
        let dark = app.is_dark();
        window.set_dark(dark);
        let mut gfx = Gfx::new(text, ATLAS);
        let mut start = StartState::Normal;
        if !restored && self.dock_spec().is_none() && self.config_startup == ConfigStartup::Ready {
            if !capturing() || std::env::var_os("ASTER_CAPTURE_SIZE").is_none() {
                if let Some((w, h)) = app.initial_client_size(&mut gfx) { window.set_client_size(w, h); }
            }
            if !capturing() { start = self.config.window.start_state; }
            app.set_fullscreen(start == StartState::FullScreen);
        }
        match crate::background::png(std::io::Cursor::new(include_bytes!("../../../../assets/aster-128.png"))) {
            Ok(icon) => gfx.add_image(aster_core::settings::APPLICATION_ICON, icon.size[0], icon.size[1], icon.rgba),
            Err(error) => tracing::error!(%error, "Could not decode the application icon"),
        }
        if self.windows.is_empty() { self.final_save = None; }
        self.windows.insert(window.id(), State { app, imports: crossbeam_channel::bounded(0), pastes: Default::default(), queued: VecDeque::new(), preview: None, flow, output: HashMap::new(), gfx, renderer: None, surface: Default::default(), activate_after_move: false, views: Default::default(), archive: Default::default(), quake: Default::default() });
        if let Some(message) = launch {
            let _ = message.reply.send(Ok(String::new()));
        }
        if let Some((source, pane)) = pane_move {
            if !self.move_window_pane(source, window.id(), pane) { self.windows.get_mut(&window.id()).unwrap().app.open_default_tab(); }
        }
        if first && self.config_startup != ConfigStartup::Prompt {
            self.open_pending_windows(window, dark, !hidden);
            self.applied = Default::default();
            self.waker.wake();
            self.apply_window_prefs(window);
            self.refresh_jump_list();
            if self.config.system.url_scheme || !capturing() {
                self.set_url_scheme(self.config.system.url_scheme);
            }
            if self.config.system.explorer_menu || cfg!(target_os = "linux") {
                self.apply_explorer_menu(self.config.system.explorer_menu);
            }
        }
        window.request_redraw();
        start
    }

    fn event(&mut self, window: &Win<P>, event: Event) {
        if self.restarting { return; }
        if matches!(event, Event::AccessibilityRefresh) {
            if let Some(state) = self.windows.get_mut(&window.id()) {
                if publish_accessibility(window, || state.app.accessibility_tree()) { window.request_redraw(); }
            }
            return;
        }
        let maintain = maintain_sessions(&event);
        let refresh_accessibility = matches!(event, Event::Focus(_) | Event::Accessibility(_));
        if matches!(event, Event::NotificationClicked(_)) {
            self.quake_visibility(window, true);
        }
        if matches!(event, Event::Focus(true)) {
            self.last_focused = Some(window.id());
            self.reload_config(false);
            if let Err(crossbeam_channel::TrySendError::Disconnected(())) = self.profile_files.try_send(()) {
                tracing::error!("profile file worker stopped");
            }
            if self.windows.keys().min() == Some(&window.id()) {
                self.apply_window_prefs(window);
            }
        }
        if matches!(event, Event::GlobalHotkey) { self.toggle_window(window); return; }
        if matches!(event, Event::Focus(false)) && self.config.appearance.dock_hide_on_blur && self.dock_spec().is_some() && self.windows.keys().min() == Some(&window.id()) {
            self.quake_visibility(window, false);
        }
        if matches!(event, Event::SessionEnding) {
            self.stop_forwarding();
            if !self.closing_session { self.save_session(); }
            self.closing_session = true;
        }
        if let Some(s) = self.windows.get_mut(&window.id()) {
            if matches!(event, Event::Resized { .. }) {
                s.app.set_fullscreen(window.is_fullscreen());
            }
            if matches!(event, Event::Timer) {
                s.surface.on_timer(std::time::Instant::now(), |ms| window.set_timer(ms), || window.request_redraw());
                s.quake.advance(window, s.app.animations(), s.app.clock());
            }
            if matches!(event, Event::Focus(true)) && s.surface.shown() {
                window.request_redraw();
            }
            s.app.on_event(event);
            if refresh_accessibility { publish_accessibility(window, || s.app.accessibility_tree()); }
        }
        self.apply(window, maintain);
    }

    fn hit_test(&mut self, window: &Win<P>, x: f32, y: f32) -> HitArea {
        self.windows.get(&window.id()).map_or(HitArea::Client, |s| s.app.hit_test(x, y))
    }

    fn redraw(&mut self, window: &Win<P>) {
        let id = window.id();
        if !window.can_draw() {
            if let Some(state) = self.windows.get_mut(&id) {
                state.flow.set_drawable(false);
                self.idle_uploads.hidden(id, &mut state.gfx.uploads);
            }
            return;
        }
        let Some(s) = self.windows.get_mut(&id) else { return };
        let (w, h) = window.size();
        let create = || {
            let _span = tracing::info_span!("rendering", requested_software = self.software_rendering).entered();
            Self::device(&mut self.device, self.software_rendering).and_then(|device| P::Renderer::new(device, window, ATLAS))
        };
        match prepare_frame(&mut s.surface, &mut s.renderer, &mut s.app, &mut s.gfx, create, (w, h, window.scale(), window.is_maximized())) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                self.surface_failure(window, error);
                return;
            }
        }
        publish_accessibility(window, || s.app.accessibility_tree());
        let renderer = s.renderer.as_mut().expect("renderer");
        renderer.resize(w, h);
        for (slot, offset) in &s.gfx.uploads.rects {
            let len = (slot.w * slot.h * 4) as usize;
            renderer.upload(*slot, &s.gfx.uploads.data[*offset..*offset + len]);
        }
        s.gfx.dl.full_damage |= !s.gfx.uploads.rects.is_empty();
        self.idle_uploads.submitted(id, &mut s.gfx.uploads);
        match renderer.render(&s.gfx.dl) {
            Ok(()) => s.flow.frame_drawn(),
            Err(RenderError::DeviceLost) => {
                tracing::warn!("graphics device lost");
                s.renderer = None;
                crate::graphics_device::forget_lost(&mut self.device, P::Renderer::device_lost);
                window.request_redraw();
            }
            Err(RenderError::Other(e)) => tracing::error!("render: {e}"),
        }
        self.apply(window, true);
    }

    fn before_wait(&mut self, now: std::time::Instant) -> Option<std::time::Instant> {
        if let Some((cause, exe, deadline)) = self.restart_wait.take() {
            if !self.resuming_shells() {
                self.prepare_restart_session(cause, exe);
            } else if now >= deadline {
                self.restart_error(cause, aster_core::session_manager::resume_timeout());
            } else {
                self.restart_wait = Some((cause, exe, deadline));
            }
        }
        if self.checkpoint_schedule.due(now) { self.checkpoint_session(); }
        if self.writes.retry_due(now) { self.retry_settings(); }
        let idle = self.idle_uploads.expire(now, |id| {
            if let Some(state) = self.windows.get_mut(&id) { state.gfx.uploads.release_idle(); }
        });
        self.checkpoint_schedule.deadline().into_iter().chain(idle).chain(self.restart_wait.as_ref().map(|wait| wait.2)).chain(self.writes.retry_at()).min()
    }

    fn before_wake(&mut self) {
        if self.installation_quit { return; }
        self.drain_updates();
        if self.restarting { return; }
        self.drain_store();
        if !self.restarting { self.drain_exits(); }
    }

    fn effects_ready(&mut self, window: &Win<P>) {
        if self.installation_quit || self.restarting { return self.close_window(window); }
        self.apply(window, false);
    }

    fn woken(&mut self, window: &Win<P>) {
        if self.installation_quit || self.restarting { return self.close_window(window); }
        if self.startup_config.as_ref().is_some_and(|(id, _)| *id == window.id()) {
            if let Some((_, config)) = self.startup_config.take() {
                self.finish_config_start(window, Some(*config));
            }
        }
        if self.window_prefs_dirty && self.windows.keys().min() == Some(&window.id()) {
            self.window_prefs_dirty = false;
            self.apply_window_prefs(window);
        }
        self.drain_requests(window);
        if self.installation_quit {
            return self.close_window(window);
        }
        if let Some(s) = self.windows.get_mut(&window.id()) {
            if std::mem::take(&mut s.activate_after_move) { window.activate(); }
            s.app.woken();
        }
        if cfg!(windows) && self.request_target() == Some(window.id())
            && self.windows.get(&window.id()).and_then(|s| folder_candidate(&s.app, &self.recent_folders))
                .is_some_and(|folder| aster_core::jump_list::remember_folder(&mut self.recent_folders, &folder))
        {
            self.refresh_jump_list();
        }
        self.apply(window, true);
    }

    fn destroyed(&mut self, window: &Win<P>) {
        let id = window.id();
        let keep = if self.restarting {
            self.restart_revision.take_confirmed(id)
        } else { Default::default() };
        if self.retry_save {
            self.save_session();
        }
        let primary = self.windows.keys().min() == Some(&id);
        self.scans.close_window(id);
        self.history_jobs.close(id);
        self.search_requests.cancel(id);
        self.local_spawns.cancel_window(id, &keep);
        if let Some(mut s) = self.windows.remove(&id) {
            if !self.windows.is_empty() && !self.restarting && self.config.terminal.remember_closed_tabs {
                self.retired.retain(s.app.take_closing_snapshot().unwrap_or_else(|| s.app.session_snapshot()));
            }
            s.app.close_all();
            for e in s.queued.into_iter().flat_map(|(effects, _)| effects).chain(s.app.take_effects()) {
                if let Effect::Kill { pane, host_id } = e {
                    self.stop_session(id, pane, host_id, keep.contains(&pane));
                }
            }
        }
        self.vault_access.remove(&id);
        self.remotes.retain(|(w, _), _| *w != id);
        self.serials.retain(|(w, _), _| *w != id);
        let remaining: Vec<_> = self.sessions.keys().filter_map(|&(w, pane)| (w == id).then_some(pane)).collect();
        for pane in remaining { self.stop_session(id, pane, None, keep.contains(&pane)); }
        self.sync_sleep_guard();
        self.checkpoint_schedule = Default::default();
        self.checkpoint_session();
        if self.windows.is_empty() { self.closing_session = false; }
        else if primary && !self.restarting && !self.installation_quit {
            self.window_prefs_dirty = true;
            self.waker.wake();
        }
    }
}

pub(super) fn maintain_sessions(event: &Event) -> bool {
    !matches!(event, Event::MouseMove { .. } | Event::MouseLeave)
}

pub(super) fn install_close_probe(app: &mut App, probe: aster_core::app::ChildrenBatchProbe) {
    app.set_children_batch_probe(probe);
}

pub(super) fn publish_accessibility(window: &impl Window, tree: impl FnOnce() -> aster_core::accessibility::Tree) -> bool {
    let active = window.accessibility_active();
    if active { window.update_accessibility(tree()); }
    active
}

pub(super) fn prepare_frame<B: TextBackend, R, E>(
    surface: &mut crate::render_state::Retry, renderer: &mut Option<R>, app: &mut App, gfx: &mut Gfx<B>,
    create: impl FnOnce() -> Result<R, E>, viewport: (u32, u32, f32, bool),
) -> Result<bool, E> {
    if !surface.ready() { return Ok(false); }
    if renderer.is_none() {
        *renderer = Some(create()?);
        surface.restored();
        gfx.reset_atlas();
    }
    let (width, height, scale, maximized) = viewport;
    app.set_viewport(width, height, scale);
    app.frame(gfx, maximized);
    Ok(true)
}

pub(super) fn folder_candidate(app: &App, folders: &[String]) -> Option<String> {
    let pane = app.cli_focused_id()?;
    let profile = app.pane_profile_id(pane)?;
    if !app.pane_allows_output_stream(pane) || profile.starts_with("ssh:") || profile.starts_with("local:wsl") { return None; }
    if let Some(first) = folders.first() {
        let terminal = app.terminal(pane)?;
        #[cfg(test)]
        tests::FOLDER_LOCKS.set(tests::FOLDER_LOCKS.get()+1);
        let terminal = terminal.lock();
        let normalize = |b: u8| if b == b'/' { b'\\' } else { b.to_ascii_lowercase() };
        let cwd = terminal.cwd()?.trim_end_matches(['/', '\\']);
        if cwd.bytes().map(normalize).eq(first.trim_end_matches(['/', '\\']).bytes().map(normalize)) { return None; }
    }
    app.reported_local_cwd()
}

impl<P: Platform> Handler<P> {
    fn surface_failure(&mut self, window: &Win<P>, error: aster_platform::PlatformError) {
        use aster_core::i18n::t;
        use aster_core::notifications::Notification;
        tracing::error!("renderer: {error}");
        let Some(state) = self.windows.get_mut(&window.id()) else { return };
        state.flow.set_drawable(false);
        if let Some(ms) = state.surface.failed(std::time::Instant::now()) {
            window.set_timer(ms);
        } else {
            window.notify(Notification {
                target: state.app.window_notification_target(), withdrawn: None,
                title: t("Rendering").into(), body: error.localized(), action: t("Try again").into(),
            });
            window.request_attention();
        }
    }

    fn device(current: &mut Option<Device<P>>, software: bool) -> Result<&Device<P>, aster_platform::PlatformError> {
        crate::graphics_device::current(current, software, P::Renderer::device_lost, P::Renderer::device)
    }

    fn new_app(&self, window: &Win<P>, wake: aster_core::app::Wake) -> App {
        let home = P::home_dir().map(|p| p.to_string_lossy().into_owned());
        let mut app = App::new(self.config.clone(), self.profiles.clone(), window.is_dark_mode(), home, wake);
        app.set_primary_selection_enabled(Win::<P>::USES_PRIMARY_SELECTION);
        app.local_hms = P::local_hms;
        app.offered_grants = self.offered_grants.clone();
        if crate::safe_mode() {
            app.notify_safe_mode();
        }
        app.share_window_ids(self.pane_ids.clone(), self.transfer_ids.clone());
        app.set_extensions(self.installed_extensions.clone());
        app.set_ssh_algorithm_catalog(aster_ssh::algorithm_catalog());
        app.set_restart_baseline(self.restart_baseline.clone());
        if let Some((monospace, all)) = &self.font_families {
            app.set_font_families(monospace.clone(), all.clone());
        }
        let (w, h) = window.size();
        app.set_viewport(w, h, window.scale());
        app.set_ssh(self.sources.system_ssh.clone());
        app.set_config_path(self.config_path.as_ref().map(|p| p.to_string_lossy().into_owned()));
        if let Some(installed) = self.launcher_installed {
            app.set_launcher_installed(installed);
        }
        app.set_start_menu_shortcut(self.start_menu_shortcut);
        app.set_installation(self.installation);
        app.set_tray_supported(P::TRAY_SUPPORTED);
        app.set_default_terminal_state(self.default_terminal);
        app.set_system_language(&P::ui_language());
        app.warn_read_only_config();
        app.set_config_status(self.writes.status());
        app.vault_state(self.vault_view.clone());
        app.set_sync_view(self.sync_view.clone());
        app.set_config_encrypted(self.config.vault.encrypt_config || self.config_startup != ConfigStartup::Ready);
        app.set_local_hostname(self.local_hostname.clone());
        let folder_waker = self.waker.clone();
        let copy_events = self.store_events.clone();
        let owner = window.id();
        window.set_clipboard_failure(Arc::new(move || copy_events.post(StoreEvent::ClipboardFailed(owner))));
        app.set_clipboard_queue(window.clipboard_queue());
        app.set_folder_queue(self.local_spawns.folder_queue(crate::process_folder::fresh::<P>, Arc::new(move || folder_waker.wake())));
        install_close_probe(&mut app, Arc::new(P::probe_children));
        app.set_can_elevate(P::can_elevate());
        app.set_recent(self.recent.clone());
        app
    }

    pub(super) fn sync_sleep_guard(&mut self) {
        if self.windows.values().any(|s| s.app.needs_awake()) {
            self.sleep_guard.get_or_insert_with(P::inhibit_sleep);
        } else {
            self.sleep_guard = None;
        }
    }

    pub(super) fn toggle_fullscreen(&mut self, window: &Win<P>) {
        let id = window.id();
        window.toggle_fullscreen();
        if let Some(s) = self.windows.get_mut(&id) {
            s.app.set_fullscreen(window.is_fullscreen());
        }
    }

    pub(super) fn snapshot_windows(&mut self, id: WindowId, name: String) {
        let Some(state) = self.windows.get(&id) else { return };
        let mut others: Vec<_> = self.windows.iter().filter(|(other, _)| **other != id).collect();
        others.sort_unstable_by_key(|(id, _)| **id);
        let (config, snapshot) = state.app.build_window_snapshot(&name, Some(others.into_iter().map(|(_, s)| &s.app).collect()));
        if let Some(state) = self.windows.get_mut(&id) { state.app.store_snapshot(config, snapshot); }
    }

    pub(super) fn open_new_window(&mut self, window: &Win<P>, content: WindowContent) {
        let id = window.id();
        let request = self.window_content.add(id, content);
        window.open_window_for(request, WindowOptions { frame: self.config.appearance.window_frame, title: "Aster".into(), placement: None, dark: self.windows.get(&id).is_none_or(|s| s.app.is_dark()), visible: true });
    }

    pub(super) fn set_window_timer(&mut self, window: &Win<P>, ms: u32) {
        let id = window.id();
        if let Some(s) = self.windows.get_mut(&id) {
            let ms = if s.quake.target().is_some() { ms.min(crate::quake::FRAME_MS) } else { ms };
            window.set_timer(s.surface.schedule(std::time::Instant::now(), ms));
        }
    }

    pub(super) fn set_window_surface(&mut self, window: &Win<P>, backdrop: aster_core::config::Backdrop, blur: f32) {
        let id = window.id();
        let got = window.set_surface(backdrop, blur);
        if let Some(s) = self.windows.get_mut(&id) {
            s.app.set_surface(got.translucent, got.backdrop);
        }
    }

    pub(super) fn ring_bell(&mut self, window: &Win<P>) {
        let id = window.id();
        if !P::beep() {
            if let Some(s) = self.windows.get_mut(&id) {
                s.app.flash_bell();
                window.request_redraw();
            }
        }
    }

    pub(super) fn clipboard_failed(&mut self, id: WindowId) {
        if let Some(state) = self.windows.get_mut(&id) {
            let text = aster_core::i18n::tf("Failed: {error}", &[("error", aster_core::i18n::t("Copy"))]);
            state.app.extension_action(aster_core::extensions::Action::Notify(text));
        }
    }
}
