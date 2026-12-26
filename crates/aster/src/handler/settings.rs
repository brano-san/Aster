use super::*;

impl<P: Platform> Handler<P> {
    pub(super) fn save_config(&mut self, text: String, scheme: Option<(&str, Option<&str>)>) {
        if self.raw_save_pending {
            self.apply_config(self.config.clone());
            self.show_config_status(ConfigStatus::Saving);
            return;
        }
        let Ok(mut config) = Config::parse_with(&text, self.config.included.clone()) else { return };
        if self.config.read_only() || config.read_only() { return; }
        config.vault.sealed.clone_from(&self.config.vault.sealed);
        config.vault.encrypt_config = self.config.vault.encrypt_config;
        let base = self.config.clone();
        if let Some((old, new)) = scheme {
            for state in self.windows.values_mut() {
                state.app.replace_pane_scheme(old, new);
            }
        }
        self.apply_config(config.clone());
        if self.config_startup != ConfigStartup::Ready { return; }
        let batch = self.writes.begin();
        if !self.writes.repeating() { self.show_config_status(ConfigStatus::Saving); }
        let events = self.store_events.clone();
        let revision = self.writes.revision;
        let path = self.config_path.clone();
        let access = self.config_access.clone();
        if !self.secrets.save_settings(&mut self.writes, base, move |sealed, base| {
            if let Some(path) = path {
                match batch.save(&access, &path, &mut config, sealed, base) {
                    Ok(()) => {
                        events.post(StoreEvent::ConfigStatus(revision, None, false));
                        return Some((config.vault.sealed, config.vault.remember_minutes));
                    }
                    Err(e) => {
                        tracing::error!("{}: {e}", path.display());
                        events.post(StoreEvent::ConfigStatus(revision, Some(aster_core::i18n::io_error(&e)), crate::config_file::worth_retrying(&e)));
                    }
                }
            } else {
                events.post(StoreEvent::ConfigStatus(revision, Some(aster_core::i18n::t("Config folder unavailable").into()), false));
            }
            Some((sealed.to_owned(), config.vault.remember_minutes))
        }) {
            self.writes.commit(revision, Some(aster_core::i18n::t("The config file could not be read").into()));
            self.show_config_status(self.writes.status());
        }
    }

    pub(super) fn retry_settings(&mut self) {
        if self.raw_save_pending || !self.writes.pending() && self.writes.unsent.is_none() { return self.reload_config(true); }
        self.save_config(self.config.to_text(), None);
    }

    pub(super) fn discard_settings(&mut self) {
        if self.raw_save_pending { return; }
        self.writes.discard();
        self.reload_config(true);
    }

    pub(super) fn unlock_config(&mut self, window: WindowId, request: u64, passphrase: String) {
        if self.config_startup != ConfigStartup::Prompt { return; }
        let path = self.config_path.clone();
        let access = self.config_access.clone();
        let events = self.store_events.clone();
        if !self.secrets.sync_config(move |_| {
            let result = path.ok_or(VaultIssue::ConfigReadFailed).and_then(|path| {
                with_access(&access, |guard| Ok(guard.unlock(&path, &passphrase))).map_err(|_| VaultIssue::ConfigReadFailed)?.map(Box::new)
            });
            events.post(StoreEvent::ConfigOpened(window, request, result));
            None
        }) {
            if let Some(state) = self.windows.get_mut(&window) {
                state.app.config_unlock_error(request, VaultIssue::Unavailable);
            }
        }
    }

    pub(super) fn protect_config(&mut self, window: WindowId, request: u64, enabled: bool, passphrase: String) {
        let path = self.config_path.clone();
        let access = self.config_access.clone();
        let events = self.store_events.clone();
        if !self.secrets.sync_config(move |sealed| {
            let result = path.ok_or(VaultIssue::SaveFailed).and_then(|path| {
                with_access(&access, |guard| Ok(guard.set_encryption(&path, sealed, &passphrase, enabled))).map_err(|_| VaultIssue::SaveFailed)?
            });
            if result.is_ok() {
                events.post(StoreEvent::ConfigEncryption(enabled));
            }
            events.post(StoreEvent::VaultReply(window, request, result.map(|()| VaultReply::Applied)));
            None
        }) {
            if let Some(state) = self.windows.get_mut(&window) {
                state.app.vault_reply(request, Err(VaultIssue::Unavailable));
            }
        }
    }

    pub(super) fn finish_config_start(&mut self, window: &Win<P>, config: Option<Config>) {
        if self.config_startup != ConfigStartup::Prompt { return; }
        self.startup_config = None;
        if let Some(config) = config {
            if !config.terminal.recover_tabs && !config.terminal.persistent_sessions && !crate::update::restarted() {
                self.pending = if config.terminal.remember_closed_tabs { closed_only(std::mem::take(&mut self.pending)) } else { Vec::new() };
            }
            if !config.terminal.remember_closed_tabs {
                self.pending = crate::session_store::saved_windows(std::mem::take(&mut self.pending).into_iter(), false);
            }
            if config.terminal.persistent_sessions && !capturing() {
                self.local_spawns.prepare_restore::<P>(&self.pending);
            }
            let sealed = config.vault.sealed.clone();
            let minutes = config.vault.remember_minutes;
            self.show_vault(VaultView { configured: !sealed.is_empty(), ..VaultView::default() });
            self.secrets.sync_config(move |_| Some((sealed, minutes)));
            self.restart_baseline = RestartSettings::from_config(&config);
            for state in self.windows.values_mut() {
                state.app.set_restart_baseline(self.restart_baseline.clone());
            }
            self.apply_config(config);
            self.config_startup = ConfigStartup::Ready;
            self.reload_config(true);
            self.automatic_config_sync();
        } else {
            self.config_startup = ConfigStartup::Skipped;
            self.pending.clear();
            self.recent.clear();
            self.recent_folders.clear();
        }
        let (saved, request) = self.take_window_startup();
        let docked = self.dock_spec().is_some();
        if let Some(state) = self.windows.get_mut(&window.id()) {
            state.app.dismiss_config_unlock();
            state.app.set_recent(self.recent.clone());
            let queued = QueuedLaunch::take(&mut self.waiting_queries, request.as_ref());
            populate_window(&mut state.app, saved, true, request, std::mem::take(&mut self.first_run), queued);
            if !docked && !capturing() && self.config_startup == ConfigStartup::Ready {
                if let Some(saved) = self.locked_placement.take().filter(|_| self.config.window.remember_geometry) {
                    window.restore_placement(saved);
                } else {
                    if let Some((w, h)) = state.app.initial_client_size(&mut state.gfx) { window.set_client_size(w, h); }
                    match self.config.window.start_state {
                        StartState::Normal => {}
                        StartState::Maximized if !window.is_maximized() => window.toggle_maximize(),
                        StartState::FullScreen if !window.is_fullscreen() => window.toggle_fullscreen(),
                        _ => {}
                    }
                }
            }
            let dark = state.app.is_dark();
            window.set_dark(dark);
            self.open_pending_windows(window, dark, true);
            self.apply_window_prefs(window);
            window.request_redraw();
        }
    }

    pub(super) fn save_raw_config(&mut self, id: WindowId, text: String, expected: Option<String>) {
        let unavailable = if self.raw_save_pending {
            Some(aster_core::i18n::t("Saving configuration…").into())
        } else if self.config.read_only() {
            Some(self.config.read_only_message())
        } else if self.config_path.is_none() {
            Some(aster_core::i18n::t("Config folder unavailable").into())
        } else {
            None
        };
        if let Some(error) = unavailable {
            if let Some(state) = self.windows.get_mut(&id) { state.app.config_editor_failed(error); }
            return;
        }
        let path = self.config_path.clone().unwrap();
        self.writes.begin_raw();
        self.raw_save_pending = self.secrets.sync_config({
            let events = self.store_events.clone();
            let access = self.config_access.clone();
            move |_| match with_access(&access, |guard| guard.save_raw(&path, expected.as_deref(), &text)) {
                Ok(config) => {
                    let vault = (config.vault.sealed.clone(), config.vault.remember_minutes);
                    events.post(StoreEvent::RawConfigSaved(id, Ok((text, Box::new(config)))));
                    Some(vault)
                }
                Err(error) => {
                    events.post(StoreEvent::RawConfigSaved(id, Err(aster_core::i18n::io_error(&error))));
                    None
                }
            }
        });
        if !self.raw_save_pending {
            self.writes.finish_raw(false);
            self.reload_config(true);
            if let Some(state) = self.windows.get_mut(&id) {
                state.app.config_editor_failed(aster_core::i18n::t("The config file could not be read").into());
            }
        }
    }

    pub fn report_config_error(&mut self, error: String) { self.writes.read(ConfigStatus::Unreadable(error)); }

    pub(super) fn show_config_status(&mut self, status: ConfigStatus) {
        for state in self.windows.values_mut() {
            state.app.set_config_status(status.clone());
        }
    }

    pub(super) fn apply_config(&mut self, config: Config) {
        if !config.terminal.remember_closed_tabs { self.retired = Default::default(); }
        for s in self.windows.values_mut() {
            if s.app.config() != &config {
                s.app.set_config(config.clone());
            }
        }
        let starting = self.config_startup == ConfigStartup::Prompt;
        if starting || config.extensions.disabled != self.config.extensions.disabled {
            self.scan_extensions(&config);
        } else if config.privacy != self.config.privacy {
            self.extensions.privacy(&config.privacy);
        }
        let explorer = config.system.explorer_menu;
        if (starting && (explorer || cfg!(target_os = "linux"))) || explorer != self.config.system.explorer_menu || (explorer && config.appearance.language != self.config.appearance.language) {
            self.apply_explorer_menu(explorer);
        }
        if starting || config.profiles != self.config.profiles {
            self.update_launcher(&config, None);
        }
        if starting || config.system.autostart != self.config.system.autostart || (config.system.autostart && crate::background_mode(&config) != crate::background_mode(&self.config)) {
            self.apply_autostart(&config);
        }
        if (starting && (config.system.url_scheme || !capturing())) || config.system.url_scheme != self.config.system.url_scheme {
            self.set_url_scheme(config.system.url_scheme);
        }
        if config.appearance != self.config.appearance || config.dock != self.config.dock {
            self.window_prefs_dirty = true;
            self.waker.wake();
        }
        let store_changed = !self.config.sync.same_target(&config.sync);
        if config.ssh.client != self.config.ssh.client {
            if let Some((revision, command)) = self.sources.switch(config.ssh.client) {
                let events = self.store_events.clone();
                let dir = self.config_dir();
                if let Err(error) = crate::worker::spawn("aster-ssh-profiles", move || {
                    events.post(StoreEvent::SshProfiles(revision, crate::ssh_profiles::discover::<P>(&command, dir.as_deref())));
                }) {
                    tracing::warn!("cannot refresh SSH profiles: {error}");
                }
            } else {
                self.refresh_profiles();
            }
        }
        self.config = config;
        if store_changed {
            if let Some((_, cancel)) = &self.sync_requested { cancel.store(true, std::sync::atomic::Ordering::Release); }
            self.sync_view.retarget();
            if self.sync_requested.is_none() { self.sync_view.status = aster_core::sync::Status::Idle; }
            self.show_sync();
        }
        self.refresh_jump_list();
    }

    pub(super) fn reload_config(&mut self, force: bool) {
        if self.config_startup != ConfigStartup::Ready { return; }
        let Some(path) = self.config_path.clone() else { return };
        let events = self.store_events.clone();
        let revision = self.writes.read_revision;
        let previous = self.config_stamp;
        let watch = self.config_watch.clone();
        let access = self.config_access.clone();
        let retry = self.store_events.clone();
        if !self.secrets.reload_config(Box::new(move |_| {
            let stamp = crate::config_file::config_stamp(&path);
            if !force && stamp.is_some() && stamp == previous {
                return None;
            }
            let mut failure = None;
            match with_access(&access, |guard| guard.load_document(&path).inspect_err(|error| failure = Some(guard.read_failure(error)))) {
                Ok((text, config)) => {
                    let includes = crate::config_file::watched_includes(&path, &text);
                    let _ = watch.send(includes);
                    let vault = config.as_ref().ok().map(|config| (config.vault.sealed.clone(), config.vault.remember_minutes));
                    events.post(StoreEvent::Config(revision, stamp, Ok(Some(text)), config.map(Box::new).map_err(ConfigStatus::Unreadable)));
                    vault
                }
                Err(e) => {
                    tracing::error!("could not load {}: {}", path.display(), e.kind());
                    let source = if e.kind() == std::io::ErrorKind::NotFound { Ok(None) } else { Err(()) };
                    events.post(StoreEvent::Config(revision, stamp, source, Err(failure.unwrap_or_else(|| ConfigStatus::Unreadable(aster_core::i18n::io_error(&e))))));
                    None
                }
            }
        }), move || retry.post(StoreEvent::ConfigChanged)) {
            self.writes.read(ConfigStatus::Unreadable(aster_core::i18n::t("The config file could not be read").into()));
            self.show_config_status(self.writes.status());
        }
    }

    pub(super) fn config_dir(&self) -> Option<PathBuf> {
        self.config_path.as_deref().and_then(Path::parent).map(ToOwned::to_owned)
    }

    pub(super) fn request_config_sync(&mut self, operation: aster_core::sync::Operation) {
        use aster_core::sync::{Issue, Operation, Status};
        if operation == Operation::Automatic && !self.sync_view.allows_automatic() { return; }
        if !self.config.sync.ready() || self.sync_requested.is_some() || self.config_startup != ConfigStartup::Ready
            || self.raw_save_pending || self.restarting || self.config.read_only() && operation != Operation::List { return; }
        let preferences = self.config.sync.clone();
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.sync_requested = Some((preferences.clone(), cancelled.clone()));
        self.sync_view.begin(&operation);
        let worker = self.sync.clone();
        let events = self.store_events.clone();
        if !self.secrets.sync_config(move |_| {
            if !worker.request(preferences, operation, cancelled) {
                events.post(StoreEvent::Sync(crate::sync::Event::Finished(Err(Issue::Unavailable))));
            }
            None
        }) {
            self.sync_requested = None;
            self.sync_view.finish(Status::Error(Issue::Unavailable));
        }
        self.show_sync();
    }

    fn automatic_config_sync(&mut self) {
        if self.config.sync.automatic {
            self.request_config_sync(aster_core::sync::Operation::Automatic);
        }
    }

    pub(super) fn sync_event(&mut self, event: crate::sync::Event) {
        use aster_core::sync::Status;
        match event {
            crate::sync::Event::Machine(machine) => {
                self.sync_view.machine = machine;
                self.automatic_config_sync();
            }
            crate::sync::Event::Tick => return self.automatic_config_sync(),
            crate::sync::Event::Finished(result) => {
                let current = self.sync_requested.take().is_some_and(|(preferences, cancelled)| !cancelled.load(std::sync::atomic::Ordering::Acquire) && preferences.same_target(&self.config.sync));
                if !current {
                    self.sync_view.finish(Status::Idle);
                    self.show_sync();
                    self.request_config_sync(aster_core::sync::Operation::List);
                    return;
                }
                match result {
                    Ok(report) => {
                        self.sync_view.entries = report.entries;
                        self.sync_view.synced = report.synced;
                        self.sync_view.finish(report.saved.map_or(Status::Idle, Status::Synced));
                        if let Some(name) = report.conflict {
                            if let Some(state) = self.request_target().and_then(|id| self.windows.get_mut(&id)) {
                                state.app.notify_sync_conflict(&name);
                            }
                            self.sync_view.conflict = Some(name);
                        } else if !report.git_conflicts.is_empty() {
                            if let Some(state) = self.request_target().and_then(|id| self.windows.get_mut(&id)) {
                                state.app.notify_git_sync_conflicts(&report.git_conflicts);
                            }
                            self.sync_view.conflict = None;
                            self.sync_view.git_conflicts = report.git_conflicts;
                        }
                        if report.applied { self.reload_config(true); }
                    }
                    Err(issue) => {
                        self.sync_view.finish(Status::Error(issue));
                        self.reload_config(true);
                    }
                }
            }
        }
        self.show_sync();
    }

    fn show_sync(&mut self) {
        for state in self.windows.values_mut() {
            state.app.set_sync_view(self.sync_view.clone());
        }
    }
}
