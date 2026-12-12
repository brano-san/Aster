use crate::app::App;
use crate::i18n::{t, tf, tn};
use crate::panes::PaneId;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Connecting { attempt: u32 },
    Connected { since: Instant },
    Reconnecting { attempt: u32, at: Instant, reason: String, ended: Instant },
    Disconnected { reason: String, ended: Instant },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Good,
    Busy,
    Bad,
}

impl Status {
    pub(crate) fn tone(&self) -> Tone {
        match self {
            Self::Connected { .. } => Tone::Good,
            Self::Connecting { .. } | Self::Reconnecting { .. } => Tone::Busy,
            Self::Disconnected { .. } => Tone::Bad,
        }
    }

    pub(crate) fn label(&self, now: Instant) -> String {
        match self {
            Self::Connecting { attempt: 0 } => t("Connecting…").to_owned(),
            Self::Connecting { attempt } => tf("Reconnecting… (attempt {attempt})", &[("attempt", &attempt.to_string())]),
            Self::Connected { .. } => t("Connected").to_owned(),
            Self::Reconnecting { attempt, at, .. } => {
                let seconds = at.saturating_duration_since(now).as_secs_f32().ceil() as u64;
                tf("{wait} (attempt {attempt})", &[("wait", &tn("Reconnecting in {n} second|Reconnecting in {n} seconds", seconds)), ("attempt", &attempt.to_string())])
            }
            Self::Disconnected { .. } => t("Disconnected").to_owned(),
        }
    }

    pub(crate) fn details(&self, now: Instant) -> Option<String> {
        let (reason, ended) = match self {
            Self::Reconnecting { reason, ended, .. } | Self::Disconnected { reason, ended } => (reason, *ended),
            Self::Connected { since } => return Some(tf("Connected {ago}", &[("ago", &ago(now.saturating_duration_since(*since)))])),
            Self::Connecting { .. } => return None,
        };
        Some(tf("{reason} · {ago}", &[("reason", reason), ("ago", &ago(now.saturating_duration_since(ended)))]))
    }

    pub(crate) fn can_reconnect(&self) -> bool {
        matches!(self, Self::Disconnected { .. } | Self::Reconnecting { .. })
    }
}

pub(crate) fn ago(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds < 60 {
        t("just now").to_owned()
    } else if seconds < 3600 {
        tn("{n} minute ago|{n} minutes ago", seconds / 60)
    } else {
        tn("{n} hour ago|{n} hours ago", seconds / 3600)
    }
}

pub(crate) fn exit_reason(code: Option<u32>) -> String {
    match code {
        Some(code) => tf("The session ended with code {code}", &[("code", &code.to_string())]),
        None => t("The connection was closed").to_owned(),
    }
}

#[derive(Default)]
pub(crate) struct Retry {
    failures: u8,
    online: Option<Instant>,
}

impl Retry {
    pub(crate) fn connected(&mut self, now: Instant) { self.online.get_or_insert(now); }

    pub(crate) fn delay(&mut self, now: Instant) -> Duration {
        if self.online.take().is_some_and(|start| now.saturating_duration_since(start) >= Duration::from_secs(60)) { self.failures = 0; }
        let seconds = (1_u64 << self.failures).min(30);
        self.failures = (self.failures + 1).min(5);
        Duration::from_secs(seconds)
    }
}

#[derive(Default)]
pub(crate) struct Tracker {
    pub(crate) status: Option<Status>,
    attempts: u32,
}

impl Tracker {
    pub(crate) fn connecting(&mut self, reconnect: bool) {
        if reconnect {
            self.attempts += 1;
        } else {
            self.attempts = 0;
        }
        self.status = Some(Status::Connecting { attempt: self.attempts });
    }

    pub(crate) fn connected(&mut self, now: Instant) {
        self.attempts = 0;
        self.status = Some(Status::Connected { since: now });
    }

    pub(crate) fn ended(&mut self, reason: String, now: Instant, reconnect_at: Option<Instant>) {
        self.status = Some(match reconnect_at {
            Some(at) => Status::Reconnecting { attempt: self.attempts + 1, at, reason, ended: now },
            None => Status::Disconnected { reason, ended: now },
        });
    }

    pub(crate) fn cancelled(&mut self) {
        if let Some(Status::Reconnecting { reason, ended, .. }) = self.status.take() {
            self.status = Some(Status::Disconnected { reason, ended });
        }
    }
}

impl App {
    pub(crate) fn ssh_connected(&mut self, pane: PaneId, host: String, now: Instant) {
        let Some(p) = self.panes.get_mut(&pane) else { return };
        p.tab_rule.ssh_host = Some(host);
        p.ssh_connecting = false;
        p.ssh_retry.connected(now);
        self.ssh_status.entry(pane).or_default().connected(now);
        self.group_result(pane, true);
        self.refresh_pane_rule(pane, true);
    }

    pub(crate) fn ssh_label(&self, pane: PaneId, status: &Status, now: Instant) -> String {
        if matches!(status, Status::Connected { .. }) {
            let p = &self.panes[&pane];
            if let Some(host) = p.tab_rule.ssh_host.as_deref().or(p.profile.ssh.as_deref()) {
                return tf("Connected · {host}", &[("host", host)]);
            }
        }
        status.label(now)
    }

    fn ssh_tracker(&mut self, pane: PaneId) -> Option<&mut Tracker> {
        let ssh = self.panes.get(&pane).is_some_and(|p| p.profile.ssh.is_some());
        ssh.then(|| self.ssh_status.entry(pane).or_default())
    }

    pub(crate) fn ssh_status_ended(&mut self, pane: PaneId, reason: String, reconnect_at: Option<Instant>) {
        let now = self.clock();
        if let Some(tracker) = self.ssh_tracker(pane) {
            tracker.ended(reason, now, reconnect_at);
        }
    }

    pub(crate) fn ssh_status_cancelled(&mut self, pane: PaneId) {
        if let Some(tracker) = self.ssh_status.get_mut(&pane) {
            tracker.cancelled();
        }
    }

    pub(crate) fn pane_ssh_status(&self, pane: PaneId) -> Option<&Status> {
        self.ssh_status.get(&pane).and_then(|tracker| tracker.status.as_ref())
    }
}

#[cfg(test)]
#[path = "../test/ssh_status.rs"]
mod tests;
