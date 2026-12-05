use crate::app::{App, Effect};
use crate::i18n::{t, tf};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub tab: u64,
    pub title: String,
    pub body: String,
    pub action: String,
}

pub(crate) struct Activity {
    last_output: Instant,
    notified: bool,
}

impl Activity {
    pub(crate) fn new(now: Instant) -> Self {
        Self { last_output: now, notified: false }
    }

    pub(crate) fn visit(&mut self) {
        self.notified = false;
    }

    fn observe(&mut self, now: Instant, background: bool, new_output: bool, silence: Duration) -> bool {
        if !background {
            self.visit();
        }
        if !new_output {
            return false;
        }
        let quiet = now.saturating_duration_since(self.last_output) >= silence;
        self.last_output = now;
        if background && quiet && !self.notified {
            self.notified = true;
            return true;
        }
        false
    }
}

impl App {
    pub(crate) fn visible_tab(&self) -> Option<u64> {
        self.tabs.get(self.active).filter(|_| self.focused).map(|tab| tab.key)
    }

    pub(crate) fn reset_activity_tracking(&mut self) {
        let now = Instant::now();
        for tab in self.all_tabs_mut() {
            tab.activity = Activity::new(now);
        }
        for pane in self.panes.values_mut() {
            pane.activity_seq = pane.terminal.lock().output_seq();
        }
    }

    pub(crate) fn poll_background_activity(&mut self, now: Instant) {
        let track_activity = self.config.notifications.activity;
        if !track_activity && !self.has_output_watch() {
            return;
        }
        let silence = Duration::from_secs(u64::from(self.config.notifications.activity_silence_seconds.clamp(1, 3600)));
        let foreground = self.tabs.get(self.active).map(|tab| tab.key);
        let visible = self.visible_tab();
        let tabs = self.tabs.iter_mut().chain(self.workspaces.iter_mut().flat_map(|workspace| &mut workspace.tabs));
        let mut notifications = Vec::new();
        for tab in tabs {
            if !track_activity && tab.output_watch.is_none() {
                continue;
            }
            let mut changed = false;
            let mut output = 0u64;
            for id in tab.root.panes() {
                if let Some(pane) = self.panes.get_mut(&id) {
                    let seq = pane.terminal.lock().output_seq();
                    output = output.wrapping_add(seq);
                    if track_activity {
                        changed |= seq != pane.activity_seq;
                        pane.activity_seq = seq;
                    }
                }
            }
            if tab.output_watch.take_if(|previous| *previous != output).is_some() {
                self.dirty = true;
                if Some(tab.key) != visible {
                    notifications.push((tab.key, t("New output")));
                }
            }
            if track_activity && tab.activity.observe(now, Some(tab.key) != foreground, changed, silence) {
                notifications.push((tab.key, t("Background tab activity")));
            }
        }
        for (key, title) in notifications {
            self.notify_tab(key, title, None, None);
        }
    }

    pub(crate) fn notify_command_finished(&mut self, key: u64, code: Option<i32>) {
        self.push(Effect::Attention);
        if self.config.notifications.command_finished {
            self.notify_tab(key, t("Command finished"), code, None);
        }
    }

    pub(crate) fn notify_long_command_finished(&mut self, key: u64, code: Option<i32>, time: &str) {
        self.push(Effect::Attention);
        self.notify_tab(key, t("Long command finished"), code, Some(&tf("Ran for {time}", &[("time", time)])));
    }

    pub(crate) fn notify_session_exit(&mut self, tab_key: u64) {
        if !self.config.notifications.command_finished {
            return;
        }
        if self.all_tabs().any(|tab| tab.key == tab_key && tab.command_watch == crate::close::CommandWatch::Off) {
            self.notify_tab(tab_key, t("Process finished"), None, None);
        }
    }

    pub(crate) fn notify_tab(&mut self, key: u64, title: &str, code: Option<i32>, detail: Option<&str>) {
        let Some(tab) = self.all_tabs().find(|tab| tab.key == key) else { return };
        let mut body = self.title_for_tab(tab);
        if let Some(code) = code {
            body.push_str(&format!("\n{} {code}", t("Exit code")));
        }
        if let Some(detail) = detail {
            body.push('\n');
            body.push_str(detail);
        }
        self.push(Effect::Notify(Notification {
            tab: key,
            title: title.to_owned(),
            body,
            action: t("Open").to_owned(),
        }));
    }

    pub(crate) fn notification_clicked(&mut self, key: u64) {
        self.show_tab_by_key(key);
    }
}

#[cfg(test)]
#[path = "../test/notifications.rs"]
mod tests;
