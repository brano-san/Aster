use crate::cli::{Command, Request};
use aster_core::session::WindowState;
use aster_platform::instance::LaunchInbox;

pub enum QueuedLaunch {
    None,
    OpensTab,
    Paste { request: Request, deadline: u64, message: aster_platform::instance::Query },
}

impl QueuedLaunch {
    pub fn take(waiting: &mut Vec<aster_platform::instance::Query>, startup: Option<&Request>) -> Self {
        if startup.is_some() { return Self::None; }
        let Some(first) = waiting.first() else { return Self::None };
        if let Ok(crate::cli::Query::Forward { request, deadline, print_id: false }) = serde_json::from_str(&first.request) {
            if matches!(request.command, Command::Paste { .. } | Command::PastePath { .. }) {
                let message = waiting.remove(0);
                if crate::cli::now_ms() >= deadline {
                    let _ = message.reply.send(Err("launch request expired".into()));
                    return Self::OpensTab;
                }
                return Self::Paste { request, deadline, message };
            }
        }
        Self::OpensTab
    }
}

#[derive(Default)]
pub struct LaunchQueue {
    pub inboxes: Vec<LaunchInbox>,
    pub deferred: Vec<String>,
    pub startup: Option<Request>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Admission { Ready, Pending, Quit }

impl LaunchQueue {
    pub fn take_startup(&mut self, pending: &mut Vec<WindowState>) -> (Option<WindowState>, Option<Request>) {
        let request = self.startup.take().filter(|r| r.command != Command::Window);
        // A console launched by Windows must leave all saved windows for the next normal start.
        let delegated = matches!(request.as_ref().map(|r| &r.command), Some(Command::DelegatedConsole { .. }));
        let saved = (!delegated && !pending.is_empty()).then(|| pending.remove(0));
        (saved, request)
    }

    pub fn collect(&mut self) -> Admission {
        for inbox in &self.inboxes {
            self.deferred.extend(inbox.messages.try_iter());
        }
        if self.deferred.iter().any(|text| text == aster_platform::INSTALLATION_QUIT)
            || self.startup.as_ref().is_some_and(|r| r.command == Command::InstallationQuit) {
            Admission::Quit
        } else if self.startup.is_some() || !self.deferred.is_empty() {
            Admission::Pending
        } else {
            Admission::Ready
        }
    }

    pub fn pause(&mut self) -> Admission {
        for inbox in &self.inboxes { inbox.pause(true); }
        self.collect()
    }

    pub fn resume(&self) {
        for inbox in &self.inboxes { inbox.pause(false); }
    }

    pub fn queue_background(&mut self) -> bool {
        if self.startup.is_some() { return false; }
        let mut used = 0;
        self.startup = self.deferred.iter().find_map(|text| {
            used += 1;
            Request::decode(text).filter(|r| r.command != Command::Hidden)
        });
        self.deferred.drain(..used);
        self.startup.is_some()
    }
}

#[cfg(test)]
#[path = "../test/launch_queue.rs"]
mod tests;
