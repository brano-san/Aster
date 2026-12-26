use super::*;

impl<P: Platform> Handler<P> {
    pub(super) fn admit_restart(&mut self, cause: Restart) -> bool {
        if self.restarting || self.installation_quit { return false; }
        match self.launches.pause() {
            Admission::Ready => true,
            Admission::Quit => { self.quit_for_installation(); false }
            Admission::Pending => {
                self.restart_error(cause, aster_core::settings::restart_pending_launch());
                false
            }
        }
    }

    pub(super) fn request_restart(&mut self, id: WindowId) {
        if self.restart_preparing || !self.admit_restart(Restart::Settings(id)) { return; }
        let path = self.config_path.clone();
        let expected = RestartSettings::from_config(&self.config);
        let access = self.config_access.clone();
        let events = self.store_events.clone();
        let revision = self.restart_revision.check();
        self.restart_preparing = self.secrets.sync_config(move |_| {
            let result = (|| {
                let path = path.ok_or_else(|| aster_core::i18n::t("Config folder unavailable").to_owned())?;
                let saved = with_access(&access, |guard| guard.load(&path)).map_err(|e| e.to_string())?;
                if RestartSettings::from_config(&saved) != expected {
                    return Err(aster_core::settings::restart_unsaved().into());
                }
                crate::update::running_exe()
            })();
            events.post(StoreEvent::RestartReady(revision, id, result));
            None
        });
        if !self.restart_preparing {
            self.restart_error(Restart::Settings(id), aster_core::settings::restart_unsaved());
        }
    }

    pub(super) fn restart_error(&mut self, cause: Restart, error: &str) {
        self.restart_revision.cancel();
        self.restart_wait = None;
        self.restart_preparing = false;
        self.launches.resume();
        self.waker.wake();
        let owner = cause.owner();
        let Some(id) = self.windows.contains_key(&owner).then_some(owner).or_else(|| self.request_target()) else { return };
        if let Some(state) = self.windows.get_mut(&id) {
            self.updates.restart_failed(cause, id, &mut state.app, error);
        }
    }

    pub(super) fn resuming_shells(&self) -> bool {
        self.local_spawns.resuming() || self.windows.values().any(|state| state.app.has_managed_resume())
    }

    pub(super) fn prepare_restart_session(&mut self, cause: Restart, exe: PathBuf) {
        if !self.admit_restart(cause) { return; }
        self.restart_preparing = true;
        self.drain_local_spawns();
        self.restart_wait = None;
        if self.resuming_shells() {
            self.restart_revision.cancel();
            self.restart_wait = Some((cause, exe, std::time::Instant::now() + std::time::Duration::from_secs(8)));
            return;
        }
        if capturing() {
            crate::update::schedule_relaunch(exe);
            self.finish_restart();
            return;
        }
        let Some(destination) = &self.session_destination else {
            return self.restart_error(cause, aster_core::i18n::t("Config folder unavailable"));
        };
        let Some(path) = destination.restart_path().map(std::path::Path::to_owned) else {
            return self.restart_error(cause, &destination.warning().unwrap_or_default());
        };
        let save = crate::restart::FinalSave::for_restart(self.final_save.as_ref(), !self.windows.is_empty(),
            !self.pending.is_empty() || self.window_content.saved().next().is_some(), || self.session_state(false));
        let revision = self.restart_revision.begin(Self::restart_layout(&self.windows, self.config.terminal.remember_closed_tabs));
        let events = self.store_events.clone();
        if !self.queue_session_save(move || {
            let result = save.map_or(Ok(()), |save| save.commit(|state| crate::session_store::save(&path, state)));
            events.post(StoreEvent::RestartSessionSaved(revision, cause, crate::session_store::restart(result, exe)));
        }) {
            self.restart_error(cause, aster_core::settings::restart_unsaved());
        }
    }

    pub(super) fn complete_restart(&mut self, revision: u64, cause: Restart, result: Result<PathBuf, String>) -> bool {
        if self.restart_revision.current(revision) && !self.admit_restart(cause) { return true; }
        self.drain_local_spawns();
        let history = self.config.terminal.remember_closed_tabs;
        let Some(current) = self.restart_revision.confirm(revision, || Self::restart_layout(&self.windows, history)) else { return false };
        match result {
            Ok(exe) if !current || self.resuming_shells() => self.prepare_restart_session(cause, exe),
            Ok(exe) => {
                crate::update::schedule_relaunch(exe);
                self.finish_restart();
                return true;
            }
            Err(error) => self.restart_error(cause, &error),
        }
        false
    }

    fn restart_layout(windows: &HashMap<WindowId, State<P>>, history: bool) -> crate::restart::Layout {
        let mut layout: Vec<_> = windows.iter().map(|(&id, state)| (id, state.app.restart_panes(), crate::restart::checkpoint(&state.app, history))).collect();
        layout.sort_unstable_by_key(|entry| entry.0);
        crate::restart::Layout(layout, history)
    }

    fn finish_restart(&mut self) {
        self.restart_revision.cancel();
        self.stop_forwarding();
        self.restart_preparing = false;
        self.closing_session = true;
        self.restarting = true;
        self.waker.wake();
    }

    fn session_state(&self, checkpoint: bool) -> SessionState {
        self.collect_session(checkpoint, Default::default())
    }

    fn collect_session(&self, checkpoint: bool, mut closing: crate::restart::Closing) -> SessionState {
        let mut ids: Vec<_> = self.windows.keys().copied().collect();
        ids.sort_unstable();
        let windows = ids.into_iter().map(|id| {
            let app = &self.windows[&id].app;
            if checkpoint { app.session_checkpoint() } else { closing.snapshot(id, app) }
        }).chain(self.pending.iter().chain(self.window_content.saved()).cloned())
            .chain((!checkpoint).then(|| self.retired.snapshot()).flatten());
        let windows = crate::session_store::saved_windows(windows, !checkpoint && self.config.terminal.remember_closed_tabs);
        SessionState { windows, recent: self.recent.clone(), recent_folders: self.recent_folders.clone() }
    }

    fn queue_session_save(&mut self, save: impl FnOnce() + Send + 'static) -> bool {
        self.checkpoint_schedule = Default::default();
        match &mut self.checkpoint {
            Some(store) => store.full(&self.local_spawns, save),
            None => self.local_spawns.enqueue_save(save),
        }
    }

    pub(super) fn checkpoint_session(&mut self) {
        if !self.config.terminal.persistent_sessions || self.restarting || self.restart_preparing || self.closing_session
            || self.config_startup != ConfigStartup::Ready || capturing() || self.windows.is_empty() { return; }
        if self.checkpoint.is_none() {
            let Some(path) = self.session_destination.as_ref().and_then(|d| d.path()).map(std::path::Path::to_owned) else { return };
            let events = self.store_events.clone();
            match crate::session_store::Store::start(move |state| crate::session_store::persist(&path, state),
                move |revision, error| events.post(StoreEvent::Checkpoint(revision, error))) {
                Ok(store) => self.checkpoint = Some(store),
                Err(error) => {
                    tracing::warn!("checkpoint worker: {error}");
                    return;
                }
            }
        }
        let state = self.session_state(true);
        if !self.checkpoint.as_mut().unwrap().checkpoint(state) {
            tracing::warn!("checkpoint worker stopped");
            self.checkpoint = None;
        }
    }

    pub(super) fn save_session(&mut self) -> bool {
        if capturing() || self.config_startup != ConfigStartup::Ready || self.windows.is_empty() { return true; }
        let Some(path) = self.session_destination.as_ref().and_then(|d| d.path()).map(std::path::Path::to_owned) else { return true };
        self.retry_save = false;
        let closing = if self.final_save.is_none() {
            crate::restart::Closing::take(self.windows.iter_mut().map(|(&id, s)| (id, &mut s.app)))
        } else { Default::default() };
        let (ready, wait) = crossbeam_channel::bounded::<crate::restart::FinalSave>(1);
        let (save, finished) = crate::local_spawn::tracked(move || {
            let Ok(save) = wait.recv() else { return };
            if let Err(e) = save.commit(|state| crate::session_store::save(&path, state)) { tracing::warn!("{}: {e}", path.display()); }
        });
        self.session_save = Some(finished);
        if !self.queue_session_save(save) {
            closing.return_to(self.windows.iter_mut().map(|(&id, s)| (id, &mut s.app)));
            self.checkpoint = None;
            self.retry_save = true;
            tracing::error!("final session save refused");
            return false;
        }
        let save = crate::restart::FinalSave::capture(self.final_save.as_ref(), || self.collect_session(false, closing));
        self.final_save = Some(save.clone());
        ready.try_send(save).is_ok()
    }

    pub(super) fn request_update(&mut self, id: WindowId, request: aster_core::update::UpdateRequest) {
        if let Some((cause, exe)) = self.updates.retry(id, &request) {
            if let Some(state) = self.windows.get_mut(&id) { state.app.on_update(aster_core::update::UpdateEvent::Installing); }
            self.prepare_restart_session(cause, exe);
        } else if !self.updates.submit(id, request) {
            if let Some(state) = self.windows.get_mut(&id) {
                state.app.on_update(aster_core::update::UpdateEvent::Failed(aster_core::update::error_off()));
            }
        }
    }

    pub(super) fn checkpoint_saved(&mut self, revision: u64, error: Option<String>) {
        if let Some(error) = self.checkpoint.as_mut().and_then(|store| store.confirm(revision, error)) {
            tracing::warn!("session checkpoint: {error}");
            let text = aster_core::i18n::tf("Cannot write {file}", &[("file", "session.json")]);
            if let Some(window) = self.request_target().and_then(|id| self.windows.get_mut(&id)) {
                window.app.extension_action(aster_core::extensions::Action::Notify(text));
            }
        }
    }
}
