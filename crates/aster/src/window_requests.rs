use aster_core::panes::PaneId;
use aster_core::profile::Profile;
use aster_core::session::WindowState;
use aster_platform::{OpenId, WindowId};
use std::collections::BTreeMap;

pub enum WindowContent {
    Default,
    Forwarded(aster_platform::instance::Query),
    Profile(Box<Profile>),
    Pane(WindowId, PaneId),
    Snapshot(String, aster_core::snapshots::SnapshotWindow),
    Restore(Box<WindowState>),
}

pub struct Request {
    pub source: WindowId,
    pub content: WindowContent,
}

impl Request {
    pub fn reject(self, pending: &mut Vec<WindowState>) -> WindowId {
        match self.content {
            WindowContent::Restore(saved) => pending.push(*saved),
            WindowContent::Forwarded(query) => fail_query(query),
            _ => {}
        }
        self.source
    }
}

pub fn fail_query(query: aster_platform::instance::Query) {
    let _ = query.reply.send(Err(aster_core::i18n::t("The pane or destination window is no longer available").to_owned()));
}

#[derive(Default)]
pub struct Requests {
    next: OpenId,
    waiting: BTreeMap<OpenId, Request>,
}

impl Requests {
    pub fn add(&mut self, source: WindowId, content: WindowContent) -> OpenId {
        self.next += 1;
        self.waiting.insert(self.next, Request { source, content });
        self.next
    }

    pub fn take(&mut self, id: OpenId) -> Option<Request> {
        self.waiting.remove(&id)
    }

    pub fn is_empty(&self) -> bool { self.waiting.is_empty() }

    pub fn saved(&self) -> impl Iterator<Item = &WindowState> {
        self.waiting.values().filter_map(|request| match &request.content {
            WindowContent::Restore(saved) => Some(saved.as_ref()),
            _ => None,
        })
    }

    pub fn cancel(&mut self, pending: &mut Vec<WindowState>) {
        for request in std::mem::take(&mut self.waiting).into_values() { request.reject(pending); }
    }
}

#[cfg(test)]
#[path = "../test/window_requests.rs"]
mod tests;
