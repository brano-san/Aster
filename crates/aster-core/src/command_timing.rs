use crate::app::App;
use crate::i18n::tf;
use crate::panes::PaneId;
use std::time::Duration;

fn should_notify_long(elapsed: Duration, threshold_seconds: u32, tab_visible: bool) -> bool {
    threshold_seconds > 0 && !tab_visible && elapsed >= Duration::from_secs(u64::from(threshold_seconds))
}

fn format_duration(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    let hours = seconds / 3600;
    let minutes = (seconds / 60) % 60;
    let seconds = seconds % 60;
    match (hours, minutes, seconds) {
        (0, 0, seconds) => tf("{seconds} s", &[("seconds", &seconds.to_string())]),
        (0, minutes, 0) => tf("{minutes} min", &[("minutes", &minutes.to_string())]),
        (0, minutes, seconds) => tf("{minutes} min {seconds} s", &[("minutes", &minutes.to_string()), ("seconds", &seconds.to_string())]),
        (hours, 0, _) => tf("{hours} h", &[("hours", &hours.to_string())]),
        (hours, minutes, _) => tf("{hours} h {minutes} min", &[("hours", &hours.to_string()), ("minutes", &minutes.to_string())]),
    }
}

impl App {
    pub fn needs_awake(&self) -> bool {
        self.offers.values().any(|(state, _)| *state == crate::app::PaneTransfer::Running)
            || self.transfers.iter().rev().any(|transfer| matches!(transfer.state, crate::files::TransferState::Running))
            || self.config.power.keep_awake_commands && self.panes.values().any(|pane| {
                pane.command_started.is_some() && pane.exited.is_none() && !pane.disconnected && pane.terminal.lock().shell_command_running()
            })
    }

    pub(crate) fn shell_command_started(&mut self, pane: PaneId, output_seq: u64) {
        let now = self.clock();
        if let Some(pane) = self.panes.get_mut(&pane).filter(|pane| pane.exited.is_none()) {
            pane.correction = None;
            pane.status.nested = crate::nested_shell::Offer::start(pane, &self.config.terminal, now, output_seq);
            pane.command_started = Some(now);
        }
    }

    pub(crate) fn shell_command_finished(&mut self, pane: PaneId, code: Option<i32>, seq: u64) {
        let started = self.panes.get_mut(&pane).and_then(|pane| {
            pane.command_seq = pane.command_seq.wrapping_add(1);
            pane.status.nested = None;
            pane.command_started.take()
        });
        if started.is_some_and(|start| self.clock().saturating_duration_since(start) > Duration::from_secs(10)) {
            if let Some(p) = self.panes.get_mut(&pane) { p.status.long_finished(); }
        }
        self.offer_correction(pane, code);
        let watched = self.finish_command_watch(pane, seq);
        if let Some(key) = watched.filter(|_| self.config.notifications.command_finished) {
            return self.notify_command_finished(key, code);
        }
        let threshold = self.config.notifications.long_command_seconds;
        if let Some(started) = started.filter(|_| threshold > 0) {
            let elapsed = self.clock().saturating_duration_since(started);
            let key = self.all_tabs().find(|tab| tab.root.contains(pane)).map(|tab| tab.key);
            if let Some(key) = key.filter(|&key| should_notify_long(elapsed, threshold, self.visible_tab() == Some(key))) {
                return self.notify_long_command_finished(key, code, &format_duration(elapsed));
            }
        }
        if let Some(key) = watched {
            self.notify_command_finished(key, code);
        }
    }
}

#[cfg(test)]
#[path = "../test/command_timing.rs"]
mod tests;
