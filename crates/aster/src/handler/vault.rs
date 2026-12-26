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
}
