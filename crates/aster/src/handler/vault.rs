use super::*;

pub(super) struct AccessPrompt {
    pub(super) session: Option<(PaneId, Receiver<()>)>,
    pub(super) issue: Option<VaultIssue>,
    pub(super) reply: Reply<Option<String>>,
}

impl<P: Platform> Handler<P> {
    pub(super) fn window_secrets(&self, window: WindowId) -> WindowSecrets {
        let events = self.store_events.clone();
        WindowSecrets::new(self.secrets.clone(), move |issue, reply| {
            events.post(StoreEvent::VaultAccess(window, AccessPrompt { issue, reply, session: None }));
        })
    }

    pub(super) fn queue_access(&mut self, window: WindowId, prompt: AccessPrompt) {
        if let Some(state) = self.windows.get_mut(&window) {
            let queue = self.vault_access.entry(window).or_default();
            if queue.is_empty() { state.app.prompt_vault_access(prompt.issue); }
            queue.push_back(prompt);
        }
    }

    pub(super) fn relocate_access(&mut self, window: WindowId, pane: PaneId, target: Option<WindowId>) {
        let Some(queue) = self.vault_access.get_mut(&window) else { return };
        let belongs = |item: &AccessPrompt| item.session.as_ref().is_some_and(|(id, _)| *id == pane);
        let active = queue.front().is_some_and(belongs);
        let (moved, kept) = std::mem::take(queue).into_iter().partition::<VecDeque<_>, _>(belongs);
        *queue = kept;
        if active {
            if let Some(state) = self.windows.get_mut(&window) {
                if let Some(prompt) = queue.front() {
                    state.app.prompt_vault_access(prompt.issue);
                } else {
                    state.app.dismiss_config_unlock();
                }
            }
        }
        if queue.is_empty() { self.vault_access.remove(&window); }
        if let Some(to) = target {
            for prompt in moved { self.queue_access(to, prompt); }
        }
    }

    pub(super) fn answer_vault_access(&mut self, window: WindowId, password: Option<String>) {
        let Some(queue) = self.vault_access.get_mut(&window) else { return };
        if let Some(prompt) = queue.pop_front() {
            (prompt.reply)(password);
        }
        if let Some(prompt) = queue.front() {
            if let Some(state) = self.windows.get_mut(&window) {
                state.app.prompt_vault_access(prompt.issue);
            }
        } else {
            self.vault_access.remove(&window);
        }
    }

    pub(super) fn vault_command(&self, window: WindowId, command: VaultCommand) {
        let Some(state) = self.windows.get(&window) else { return };
        let request = state.app.vault_request_id();
        let events = self.store_events.clone();
        let locking = matches!(command, VaultCommand::Lock);
        self.secrets.command(command, move |result| {
            if let (true, Err(issue)) = (locking, &result) { events.post(StoreEvent::SecretFailed(window, *issue)); }
            events.post(StoreEvent::VaultReply(window, request, result));
        });
    }

    pub(super) fn show_vault(&mut self, view: VaultView) {
        for s in self.windows.values_mut() {
            s.app.vault_state(view.clone());
        }
        self.vault_view = view;
    }

    pub(super) fn update_ssh_password(&mut self, id: WindowId, request: u64, destination: String, options: Box<aster_core::profile::SshOptions>, value: Option<String>) {
        use aster_core::ssh::PasswordUpdate;
        let events = self.store_events.clone();
        let secrets = self.window_secrets(id);
        let value = value.map(crate::secrets::Sensitive::new);
        let success = if value.is_some() { PasswordUpdate::Saved } else { PasswordUpdate::Forgotten };
        self.secrets.resolve_key(move || {
            let home = P::home_dir().unwrap_or_default();
            crate::remote::password_key(&destination, &options, &home)
        }, move |key| {
            let update = match key {
                Ok(Some(key)) => {
                    secrets.use_secret(SecretUse::Write(key, value), move |result| {
                        events.post(StoreEvent::SshPassword(id, request, if result.is_ok() { success } else { PasswordUpdate::Failed }));
                    });
                    return;
                }
                Ok(None) => PasswordUpdate::MissingUser,
                Err(_) => PasswordUpdate::Failed,
            };
            events.post(StoreEvent::SshPassword(id, request, update));
        });
    }

    pub(super) fn browse_ssh_keys(&mut self, id: WindowId, request: u64, directory: Option<PathBuf>, import: bool) {
        let events = self.store_events.clone();
        let started = std::thread::Builder::new().name("aster-ssh-keys".into()).spawn(move || {
            let files = crate::remote::key_files(directory, P::home_dir());
            events.post(StoreEvent::SshKeys(id, request, import, files.ok()));
        });
        if started.is_err() {
            self.store_events.post(StoreEvent::SshKeys(id, request, import, None));
        }
    }

    pub(super) fn check_secret(&mut self, id: WindowId, pane: PaneId, key: String) {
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

    pub(super) fn read_typed_secret(&mut self, id: WindowId, pane: PaneId, entry: aster_core::settings::VaultEntry, enter: bool, request: u64) {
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

    pub(super) fn read_prompt_secret(&self, id: WindowId, pane: PaneId, key: String) {
        if let Some(request) = self.windows.get(&id).and_then(|s| s.app.pending_secret_fill(pane)) {
            let events = self.store_events.clone();
            let session = self.sessions.get(&(id, pane)).map(Session::id);
            self.window_secrets(id).use_secret(SecretUse::Read(key.clone()), move |result| {
                events.post(StoreEvent::Fill { window: id, pane, session, key, request, result });
            });
        }
    }

    pub(super) fn import_ssh_identity(&self, id: WindowId, request: u64, path: PathBuf) {
        let events = self.store_events.clone();
        let Some(state) = self.windows.get(&id) else { return };
        self.window_secrets(id).until_closed(state.imports.1.clone()).use_secret(SecretUse::ImportSshIdentity(path), move |result| {
            events.post(StoreEvent::SshKeyImported(id, request, result.ok().flatten()));
        });
    }

    pub(super) fn vault_updated(&mut self, update: VaultUpdate) {
        if let Some(sealed) = update.sealed.filter(|sealed| sealed != &self.config.vault.sealed) {
            let mut config = self.config.clone();
            config.vault.sealed = sealed;
            self.apply_config(config);
            self.reload_config(true);
        }
        self.show_vault(update.view);
    }

    pub(super) fn secret_checked(&mut self, window: WindowId, pane: PaneId, key: String, line: usize, known: bool) {
        if let Some(s) = self.windows.get_mut(&window) {
            if s.app.password_prompt(pane).is_some_and(|p| p.key == key && p.line == line) {
                s.app.secret_known(pane, known);
            }
        }
    }

    pub(super) fn type_secret(&mut self, window: WindowId, pane: PaneId, session: u64, request: u64, enter: bool, result: Result<Option<String>, VaultIssue>) {
        let Some(state) = self.windows.get_mut(&window) else { return };
        if !state.app.accept_type_secret(pane, request) { return; }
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

    pub(super) fn fill_secret(&mut self, window: WindowId, pane: PaneId, session: Option<u64>, key: String, request: u64, result: Result<Option<String>, VaultIssue>) {
        let Some(state) = self.windows.get_mut(&window) else { return };
        let Some(secret) = state.app.finish_secret_fill(pane, &key, request, result) else { return };
        let submitted = session.zip(self.sessions.get(&(window, pane))).is_some_and(|(expected, s)| s.fill_secret(expected, secret));
        if !submitted { state.app.secret_input_error(None); }
    }
}
