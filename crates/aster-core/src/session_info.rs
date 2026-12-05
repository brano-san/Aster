use crate::app::{App, Effect, TOAST};
use crate::i18n::{t, tf};
use crate::panes::PaneId;

pub struct SystemInfo {
    pub os: String,
    pub cpu: String,
    pub cores: usize,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub uptime_seconds: u64,
}

impl SystemInfo {
    fn text(&self) -> String {
        let secs = self.uptime_seconds;
        [
            tf("Operating system: {name}", &[("name", &self.os)]),
            tf("CPU: {name}", &[("name", &self.cpu)]),
            tf("Cores: {count}", &[("count", &self.cores.to_string())]),
            tf("Memory: {free} MiB free of {total} MiB", &[("free", &(self.free_bytes >> 20).to_string()), ("total", &(self.total_bytes >> 20).to_string())]),
            tf("Uptime: {days} d {hours} h {minutes} min", &[("days", &(secs / 86400).to_string()), ("hours", &(secs / 3600 % 24).to_string()), ("minutes", &(secs / 60 % 60).to_string())]),
        ].join("\n")
    }
}

impl App {
    pub(crate) fn session_info_pane(&self) -> Option<PaneId> {
        let id = self.focused_pane()?;
        let p = self.panes.get(&id)?;
        ((!p.profile.viewer && p.profile.is_local()) || self.remote_hook_pane() == Some(id)).then_some(id)
    }

    pub(crate) fn request_session_info(&mut self) {
        let Some(pane) = self.session_info_pane() else { return };
        if self.remote_hook_pane() == Some(pane) {
            self.push(Effect::RemoteShell { pane, command: aster_proto::remote_shell::Command::SessionInfo });
        } else {
            self.push(Effect::LocalSessionInfo(pane));
        }
    }

    pub fn local_session_info(&mut self, pane: PaneId, result: Result<SystemInfo, String>) {
        match result {
            Ok(info) => self.show_session_info(pane, &info.text()),
            Err(error) => self.toast(tf("Session info unavailable: {error}", &[("error", &error)]), TOAST),
        }
    }

    pub(crate) fn show_session_info(&mut self, pane: PaneId, text: &str) {
        let Some(source) = self.panes.get(&pane) else { return };
        let title = format!("{} — {}", t("Session info"), source.profile.name);
        let clean: String = text.replace("\r\n", "\n").chars().filter(|c| !c.is_control() || matches!(c, '\t' | '\n')).collect();
        self.open_viewer_tab(title, &clean);
    }
}
