use crate::app::{App, Effect};
use crate::panes::PaneId;
use crate::overlay::OverlayKind;
use crate::profile::{ExitDecision, OnExit};
use std::time::{Duration, Instant};

const RECONNECT_DELAY: Duration = Duration::from_secs(1);

impl App {
    pub(crate) fn finish_session_services(&mut self, pane: PaneId, code: Option<u32>) {
        if let Some(state) = self.panes.get(&pane) {
            self.ssh_status_ended(pane, crate::ssh_status::exit_reason(code), state.reconnect_at);
        }
        self.end_file_transfers(pane);
    }

    pub fn pane_exit_policy(&self, pane: PaneId) -> Option<OnExit> {
        self.panes.get(&pane).map(|p| p.profile.on_exit)
    }

    pub(crate) fn resume_connections(&mut self, now: Instant) {
        for (&id, pane) in &mut self.panes {
            if pane.reconnect_at.take_if(|due| *due <= now).is_some() {
                let Some(launch) = pane.retry_launch.as_deref_mut() else { continue };
                launch.cols = pane.size.cols as u16;
                launch.rows = pane.size.rows as u16;
                pane.exited = None;
                pane.ssh_connecting = launch.ssh.is_some();
                if pane.ssh_connecting {
                    self.ssh_status.entry(id).or_default().connecting(true);
                }
                self.effects.push(Effect::Spawn { pane: id, launch: launch.clone(), terminal: pane.terminal.clone(), reconnecting: true });
                self.dirty = true;
            }
        }
    }

    pub fn prepare_serial_retry(&mut self, pane: PaneId) {
        if self.panes.get(&pane).is_none_or(|p| p.profile.serial.is_none()) { return; }
        self.flush_pane_events(pane);
        self.mux_event(pane, aster_vt::multiplexer::Event::Exit);
        self.cancel_session_input(pane);
        self.cancel_session_search(pane);
        self.remove_paste_target(pane);
        self.clear_command_watch(pane);
        self.end_session_state(pane);
        let options = self.options();
        let Some(p) = self.panes.get_mut(&pane) else { return };
        p.begin_generation(pane, options, None);
        p.title = None;
        p.queued.clear();
        p.queued_inputs.clear();
        p.waiting_for_port = true;
        self.dirty = true;
        let tab_key = self.all_tabs().find(|tab| tab.root.contains(pane)).map(|tab| tab.key);
        if let Some(key) = tab_key { self.notify_session_exit(key); }
    }

    pub fn serial_reconnecting(&mut self, pane: PaneId) {
        if let Some(p) = self.panes.get_mut(&pane) { p.waiting_for_port = false; }
    }

    pub fn serial_speed_confirmed(&mut self, pane: PaneId, baud: u32) {
        let Some(p) = self.panes.get_mut(&pane) else { return };
        for launch in p.launches_mut() {
            let Some(mut settings) = launch.serial.as_deref().and_then(|spec| aster_proto::serial::parse(spec).ok()) else { continue };
            if settings.baud == baud { continue; }
            settings.baud = baud;
            launch.serial = Some(aster_proto::serial::format(&settings));
        }
    }

    pub(crate) fn restart_session(&mut self, pane: PaneId) {
        self.reset_session(pane, true);
    }

    fn cancel_session_search(&mut self, pane: PaneId) {
        if self.search.as_ref().is_some_and(|s| s.pane == pane) { self.close_search(); }
    }

    pub(crate) fn reset_session(&mut self, pane: PaneId, restart: bool) {
        if self.panes.get(&pane).is_none_or(|p| p.retry_launch.is_none()) { return; }
        self.group_result(pane, true);
        self.mux_event(pane, aster_vt::multiplexer::Event::Exit);
        self.cancel_session_input(pane);
        self.cancel_session_search(pane);
        self.abandon_file_reads(pane);
        self.end_session_state(pane);
        let options = self.options();
        let Some(p) = self.panes.get_mut(&pane) else { return };
        let Some(launch) = p.retry_launch.as_ref() else { return };
        let ssh = launch.ssh.is_some();
        if p.exited.is_none() { self.effects.push(Effect::Kill { pane, host_id: p.host_id }); }
        p.host_id = None;
        p.disconnected = !restart;
        p.ssh_retry = Default::default();
        p.begin_generation(pane, options, launch.cwd.clone());
        p.title = None;
        p.queued.clear();
        p.queued_inputs.clear();
        if !restart && ssh {
            self.ssh_status.entry(pane).or_default().ended(crate::ssh_status::exit_reason(None), Instant::now(), None);
        }
        let now = Instant::now();
        p.reconnect_at = restart.then_some(now);
        if !restart {
            p.exited = Some(None);
            let notice = crate::i18n::t("Disconnected — Enter to reconnect");
            p.terminal.lock().feed(format!("\r\n{notice}\r\n").as_bytes());
        }
        self.dirty = true;
        self.remove_paste_target(pane);
        self.clear_command_watch(pane);
        self.end_file_transfers(pane);
        if self.files.as_ref().is_some_and(|page| page.pane == pane) { self.close_files(); }
        self.resume_connections(now);
    }

    pub(crate) fn can_rerun_task(&self, pane: PaneId) -> bool {
        self.panes.get(&pane).is_some_and(|pane| pane.task_launch.is_some() && pane.exited.is_some())
    }

    pub(crate) fn rerun_task(&mut self) {
        let Some(pane) = self.focused_pane().filter(|pane| self.can_rerun_task(*pane)) else { return };
        let options = self.options();
        let launch = self.panes[&pane].task_launch.as_deref().unwrap().clone();
        self.cancel_session_input(pane);
        self.cancel_session_search(pane);
        self.end_session_state(pane);
        let p = self.panes.get_mut(&pane).unwrap();
        p.begin_generation(pane, options, launch.cwd.clone());
        p.exited = None;
        p.title = None;
        p.host_id = None;
        p.queued.clear();
        p.queued_inputs.clear();
        p.pending = Some(launch);
        self.dirty = true;
    }

    pub fn pane_clears_after_connect(&self, pane: PaneId) -> bool {
        self.panes.get(&pane).is_some_and(|p| p.profile.clear_after_connect == Some(true))
    }

    fn end_session_state(&mut self, pane: PaneId) {
        self.ssh_auth.remove(&pane);
        self.ssh_host_keys.remove(&pane);
        self.ssh_forwards.remove(&pane);
        self.ssh_forward_form.take_if(|form| form.pane == pane);
        self.overlay.take_if(|overlay| overlay.kind == OverlayKind::SshPorts(pane));
        self.offers.remove(&pane);
        self.prompts.remove(&pane);
        let Some(p) = self.panes.get_mut(&pane) else { return };
        p.cancel_layout_commands();
        p.correction = None;
        p.logging = false;
        p.log_override = None;
        p.status = Default::default();
        p.paste_progress.clear();
        p.command_started = None;
        p.ssh_connecting = false;
        p.files_only = false;
        p.waiting_for_port = false;
        p.folder.reset();
        p.pid = None;
    }

    fn settle_ended_session(&mut self, pane: PaneId, code: Option<u32>) {
        self.group_result(pane, false);
        self.abandon_file_reads(pane);
        self.flush_pane_events(pane);
        self.poll_background_activity(Instant::now());
        self.mux_event(pane,aster_vt::multiplexer::Event::Exit);
        self.cancel_session_input(pane);
        self.shell_command_session_ended(pane, code);
        if self.files.as_ref().is_some_and(|page| page.pane == pane) && self.panes.get(&pane).is_some_and(|p| p.files_only) {
            self.close_files();
        }
    }

    pub fn exited(&mut self, pane: PaneId, code: Option<u32>) {
        self.settle_ended_session(pane, code);
        let hidden = self.awaiting_undo(pane);
        let tab_key = self.all_tabs().find(|tab| tab.root.contains(pane)).map(|tab| tab.key);
        let options = self.options();
        let Some(p) = self.panes.get_mut(&pane) else { return };
        if p.exited.is_some() {
            return;
        }
        p.exited = Some(code);
        let files_only = p.files_only;
        self.end_session_state(pane);
        if hidden {
            self.finish_session_services(pane, code);
            return;
        }
        let Some(p) = self.panes.get_mut(&pane) else { return };
        let persistent = !files_only && p.profile.ssh.is_some() && p.profile.ssh_options.as_ref().and_then(|o| o.remote_session) == Some(true);
        let link_lost = persistent && code.is_none();
        let decision = p.profile.exit_decision(code);
        let failed = persistent && code == Some(255);
        if failed { p.disconnected = true; }
        match if link_lost { ExitDecision::Reconnect } else if failed || persistent && (code == Some(127) || decision == ExitDecision::Reconnect) { ExitDecision::Keep } else { decision } {
            // The console stream has ended even when Windows supplies no exit code.
            _ if p.delegated => self.close_delegated_console(pane),
            ExitDecision::Close => self.close_pane(pane),
            ExitDecision::Reconnect if p.retry_launch.is_some() => {
                let cwd = p.retry_launch.as_ref().and_then(|launch| launch.cwd.clone());
                p.begin_generation(pane, options, cwd);
                let notice = if link_lost { crate::i18n::t("Link lost — reconnecting, programs keep running on the server") } else { crate::i18n::t("[Reconnecting in 1 second. Press any key to cancel.]") };
                p.terminal.lock().feed(format!("\r\n\x1b[0;2m{notice}\x1b[0m\r\n").as_bytes());
                p.title = None;
                let now = Instant::now();
                let delay = if link_lost { p.ssh_retry.delay(now) } else { RECONNECT_DELAY };
                p.reconnect_at = Some(now + delay);
                self.cancel_session_search(pane);
                self.schedule_timer();
            }
            _ => {
                let reconnects = p.reconnects_on_key();
                let notice = match (p.task_launch.is_some(), code) {
                    (_, _) if failed => crate::i18n::t("Disconnected — Enter to reconnect").to_owned(),
                    (_, Some(c)) if reconnects => crate::i18n::tf("[Process exited with code {code}. Press any key to reconnect.]", &[("code", &c.to_string())]),
                    (_, None) if reconnects => crate::i18n::t("[Process exited. Press any key to reconnect.]").to_owned(),
                    (_, Some(127)) if persistent => crate::i18n::t("The multiplexer is not installed on the server").to_owned(),
                    (true, Some(c)) => crate::i18n::tf("[Process exited with code {code}. Enter to rerun, S to open shell here.]", &[("code", &c.to_string())]),
                    (true, None) => crate::i18n::t("[Process exited. Enter to rerun, S to open shell here.]").to_owned(),
                    (false, Some(c)) => crate::i18n::tf("[Process exited with code {code}. Press any key to close.]", &[("code", &c.to_string())]),
                    (false, None) => crate::i18n::t("[Process exited. Press any key to close.]").to_owned(),
                };
                p.terminal.lock().feed(format!("\r\n\x1b[0;2m{notice}\x1b[0m\r\n").as_bytes());
            }
        }
        if let Some(p) = self.panes.get_mut(&pane) {
            p.activity_seq = p.terminal.lock().output_seq();
        }
        self.finish_session_services(pane, code);
        if let Some(key) = tab_key {
            self.notify_session_exit(key);
        }
        self.dirty = true;
    }

    pub(crate) fn cancel_focused_reconnect(&mut self) -> bool {
        let Some(pane) = self.focused_pane() else { return false };
        let Some(p) = self.panes.get_mut(&pane) else { return false };
        if p.reconnect_at.take().is_none() {
            return false;
        }
        self.ssh_status_cancelled(pane);
        let Some(p) = self.panes.get_mut(&pane) else { return false };
        let notice = crate::i18n::t("[Reconnect cancelled. Press any key to close.]");
        p.terminal.lock().feed(format!("\r\n\x1b[0;2m{notice}\x1b[0m\r\n").as_bytes());
        self.dirty = true;
        true
    }

    pub fn spawn_failed(&mut self, pane: PaneId, message: &str) {
        if let Some(p) = self.panes.get(&pane) {
            p.terminal.lock().feed(format!("\x1b[31m{message}\x1b[0m\r\n").as_bytes());
            if matches!(p.profile.on_exit, OnExit::Auto | OnExit::Inherit) {
                self.settle_ended_session(pane, None);
                self.end_session_state(pane);
                self.end_file_transfers(pane);
                if let Some(p) = self.panes.get_mut(&pane) {
                    p.exited = Some(None);
                    let hint = if p.task_launch.is_some() { Some("[Enter to rerun, S to open shell here.]") }
                        else if p.reconnects_on_key() { Some("[Press any key to reconnect.]") }
                        else if p.profile.viewer { None } else { Some("[Press any key to close.]") };
                    if let Some(hint) = hint { p.terminal.lock().feed(format!("\r\n\x1b[0;2m{}\x1b[0m\r\n", crate::i18n::t(hint)).as_bytes()); }
                }
                self.dirty = true;
            } else {
                self.exited(pane, None);
            }
        }
        let reconnect_at = self.panes.get(&pane).and_then(|p| p.reconnect_at);
        self.ssh_status_ended(pane, message.to_owned(), reconnect_at);
    }
}
