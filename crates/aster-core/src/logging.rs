use crate::app::{App, Effect};
use crate::panes::PaneId;
use crate::secret_mask::{Patterns, PemState};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode { #[default] Off, PlainText, RawBytes }

pub const MODES: &[(&str, &str)] = &[("off", "Off"), ("plain-text", "Plain text"), ("raw-bytes", "Raw bytes")];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Settings {
    pub mode: Mode,
    pub folder: String,
    pub file_name: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self { mode: Mode::Off, folder: String::new(), file_name: "{profile}-{date}-{time}-{pid}.log".into() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Overrides {
    pub mode: Option<Mode>,
    pub folder: Option<String>,
    pub file_name: Option<String>,
}

impl Overrides {
    pub fn empty(&self) -> bool { self == &Self::default() }

    pub(crate) fn inherit(&mut self, parent: &Self) {
        self.mode = self.mode.or(parent.mode);
        if self.folder.is_none() { self.folder.clone_from(&parent.folder); }
        if self.file_name.is_none() { self.file_name.clone_from(&parent.file_name); }
    }

    pub fn resolve(&self, defaults: &Settings) -> Settings {
        Settings { mode: self.mode.unwrap_or(defaults.mode), folder: self.folder.as_ref().unwrap_or(&defaults.folder).clone(),
            file_name: self.file_name.as_ref().unwrap_or(&defaults.file_name).clone() }
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub settings: Settings,
    pub profile: String,
    pub host: String,
    pub patterns: Option<Arc<Patterns>>,
    pub pem: PemState,
    pub begun: String,
}

impl App {
    pub fn session_log_job(&self, pane: PaneId, manual: bool) -> Option<Job> {
        let p = self.panes.get(&pane)?;
        if p.profile.private || p.profile.viewer || p.exited.is_some() { return None; }
        let mut settings = p.profile.logging.resolve(&self.config.logging);
        if settings.mode == Mode::Off {
            if !manual { return None; }
            settings.mode = Mode::PlainText;
        }
        let host = p.profile.ssh.as_deref().and_then(crate::ssh::parse_target).map(|target| target.host)
            .or_else(|| p.profile.socket.clone()).unwrap_or_default();
        Some(Job { settings, profile: p.profile.name.clone(), host, patterns: self.secret_patterns.clone(), pem: PemState::default(), begun: String::new() })
    }

    pub fn take_initial_log_job(&mut self, pane: PaneId) -> Option<Job> {
        match self.panes.get_mut(&pane)?.log_override.take() {
            Some(false) => None,
            start => self.session_log_job(pane, start == Some(true)),
        }
    }

    pub(crate) fn set_session_logging(&mut self, start: bool) {
        let Some(pane) = self.focused_pane() else { return };
        let job = if start {
            let Some(mut job) = self.session_log_job(pane, true) else { return };
            if let Some(p) = self.panes.get(&pane) {
                let mut terminal = p.terminal.lock();
                self.dirty |= terminal.finish_sync();
                (job.pem, job.begun) = PemState::at_cursor(&terminal);
            }
            Some(job)
        } else { None };
        if let Some(p) = self.panes.get_mut(&pane) { p.log_override = Some(start); }
        self.push(Effect::SessionLog(pane, job));
    }

    pub fn session_log_status(&mut self, pane: PaneId, serial: u64, active: bool, error: Option<String>) {
        let Some(p) = self.panes.get_mut(&pane).filter(|p| p.log_serial <= serial) else { return };
        p.log_serial = serial;
        p.logging = active && p.exited.is_none();
        if let Some(error) = error {
            self.toast(crate::i18n::tf("Session log failed: {error}", &[("error", &error)]), crate::app::TOAST);
        }
        self.dirty = true;
    }
}
