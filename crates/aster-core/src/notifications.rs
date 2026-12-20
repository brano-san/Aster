use crate::app::{App, Effect};
use crate::i18n::{t, tf};
use std::time::{Duration, Instant};
use std::collections::VecDeque;
use std::sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering}};
use crate::panes::PaneId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Window(Option<u64>),
    Tab(u64),
    Program { pane: PaneId, ticket: u64 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotificationEnd {
    TimedOut,
    Dismissed,
    Forgotten,
}

#[derive(Clone, Debug)]
pub struct Notification {
    pub target: Target,
    pub withdrawn: Option<Arc<AtomicBool>>,
    pub title: String,
    pub body: String,
    pub action: String,
}

impl Notification {
    pub fn is_withdrawn(&self) -> bool { self.withdrawn.as_ref().is_some_and(|flag| flag.load(Ordering::Acquire)) }
}

struct Live {
    id: String,
    ticket: u64,
    generation: u64,
    report: aster_vt::NotificationReports,
    withdrawn: Arc<AtomicBool>,
}

#[derive(Default)]
pub(crate) struct ProgramNotes {
    last: Option<Instant>,
    live: VecDeque<Live>,
    pub attention: bool,
}

impl ProgramNotes {
    fn admit(&mut self, now: Instant) -> bool {
        if self.last.is_some_and(|last| now.saturating_duration_since(last) < Duration::from_secs(2)) { return false; }
        self.last = Some(now);
        true
    }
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
    pub fn window_notification_target(&self) -> Target {
        Target::Window(self.tabs.get(self.active).map(|tab| tab.key))
    }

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
        let private = self.panes.get(&tab.focus).is_some_and(|p| p.profile.private);
        let mut body = if private { t("Private tab").to_owned() } else { self.title_for_tab(tab) };
        if let Some(code) = code {
            body.push_str(&format!("\n{} {code}", t("Exit code")));
        }
        if let Some(detail) = detail.filter(|_| !private) {
            body.push('\n');
            body.push_str(detail);
        }
        self.push(Effect::Notify(Notification {
            target: Target::Tab(key),
            withdrawn: None,
            title: title.to_owned(),
            body: self.redact_output(body),
            action: t("Open").to_owned(),
        }));
    }

    pub(crate) fn program_notify(&mut self, pane: PaneId, title: String, body: String, id: String, report: aster_vt::NotificationReports, mark_attention: bool) {
        use crate::config::ProgramNotifications;
        let focused = self.focused && self.focused_pane() == Some(pane);
        match self.config.notifications.from_programs {
            ProgramNotifications::Off => return,
            ProgramNotifications::WhenNotFocused if focused => return,
            _ => {}
        }
        let Some(tab) = self.all_tabs().find(|t| t.root.contains(pane)) else { return };
        let (title, body) = if self.panes.get(&pane).is_some_and(|p| p.profile.private) {
            (t("Private tab").to_owned(), String::new())
        } else {
            let title = if title.is_empty() { self.public_tab_title(tab) } else { title };
            (self.redact_output(title), self.redact_output(body))
        };
        let now = self.clock();
        let Some(p) = self.panes.get_mut(&pane) else { return };
        if !p.notes.admit(now) { return; }
        if !id.is_empty() { self.close_program_note(pane, &id); }
        let p = self.panes.get_mut(&pane).unwrap();
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
        let withdrawn = Arc::new(AtomicBool::new(false));
        if p.notes.live.len() >= 64 {
            if let Some(old) = p.notes.live.pop_front() {
                old.withdrawn.store(true, Ordering::Release);
                self.effects.push(Effect::WithdrawNotification(old.ticket));
            }
        }
        p.notes.live.push_back(Live { id, ticket, generation: p.generation, report, withdrawn: withdrawn.clone() });
        p.notes.attention |= mark_attention && !focused;
        if mark_attention && !focused { self.workspace_index.get_mut().dirty = true; }
        self.dirty = true;
        self.push(Effect::Notify(Notification { target: Target::Program { pane, ticket }, withdrawn: Some(withdrawn), title, body, action: t("Open").into() }));
    }

    pub(crate) fn close_program_note(&mut self, pane: PaneId, id: &str) {
        let Some(p) = self.panes.get_mut(&pane) else { return };
        if let Some(pos) = p.notes.live.iter().position(|n| !id.is_empty() && n.id == id && n.generation == p.generation) {
            let note = p.notes.live.remove(pos).unwrap();
            note.withdrawn.store(true, Ordering::Release);
            self.push(Effect::WithdrawNotification(note.ticket));
        }
    }

    pub(crate) fn notification_ended(&mut self, target: Target, reason: NotificationEnd) {
        if reason == NotificationEnd::TimedOut { return; }
        let Target::Program { pane, ticket } = target else { return };
        let Some(p) = self.panes.get_mut(&pane) else { return };
        let Some(pos) = p.notes.live.iter().position(|n| n.ticket == ticket && n.generation == p.generation) else { return };
        let note = p.notes.live.remove(pos).unwrap();
        if reason == NotificationEnd::Dismissed && note.report.close && p.exited.is_none() && !p.disconnected {
            self.push(Effect::Write { pane, origin: None, bytes: format!("\x1b]99;i={}:p=close;\x1b\\", note.id).into_bytes() });
        }
    }

    pub(crate) fn notification_clicked(&mut self, target: Target) {
        let (pane, ticket) = match target {
            Target::Window(None) => return,
            Target::Window(Some(key)) | Target::Tab(key) => return self.show_tab_by_key(key),
            Target::Program { pane, ticket } => (pane, ticket),
        };
        let Some(p) = self.panes.get_mut(&pane) else { return };
        let Some(pos) = p.notes.live.iter().position(|n| n.ticket == ticket && n.generation == p.generation) else { return };
        let note = p.notes.live.remove(pos).unwrap();
        let key = self.all_tabs().find(|t| t.root.contains(pane)).map(|t| t.key);
        if let Some(key) = key {
            self.show_tab_by_key(key);
            self.focus_pane(pane);
            if note.report.activation && self.panes.get(&pane).is_some_and(|p| p.exited.is_none() && !p.disconnected) {
                self.push(Effect::Write { pane, origin: None, bytes: format!("\x1b]99;i={};\x1b\\", note.id).into_bytes() });
            }
        }
    }
}

#[cfg(test)]
#[path = "../test/notifications.rs"]
mod tests;
