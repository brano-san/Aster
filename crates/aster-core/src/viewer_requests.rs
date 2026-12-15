use crate::app::App;
use crate::file_viewer::{Document, Source};
use crate::files::FileRequest;
use crate::panes::PaneId;
use crate::terminal_events::Route;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

type ViewerResult = std::result::Result<Arc<Document>, String>;

enum State {
    Waiting,
    Reading,
    Ready(ViewerResult),
    Done,
}

pub(crate) struct Connection {
    owner: Route,
    generation: u64,
    links: Mutex<Vec<(PaneId, Sender)>>,
}

struct Request {
    connection: std::sync::Weak<Connection>,
    pane: PaneId,
    generation: u64,
    remote: String,
    owner: Route,
    target: Route,
    state: Mutex<State>,
}

fn wake(route: &Route) {
    let notify = route.read().unwrap().1.clone();
    notify();
}

struct Sender(Arc<Request>);

impl Drop for Sender {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        if matches!(*state, State::Waiting | State::Reading) {
            *state = State::Ready(Err(crate::i18n::t("the connection is closed").into()));
            drop(state);
            wake(&self.0.target);
        }
    }
}

struct Pending(Arc<Request>);

impl Drop for Pending {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        if matches!(*state, State::Waiting | State::Reading) {
            *state = State::Done;
            drop(state);
            wake(&self.0.owner);
        }
    }
}

#[derive(Default)]
pub(crate) struct Requests {
    pub(crate) previews: BTreeMap<PaneId, (u64, String)>,
    connections: BTreeMap<PaneId, Arc<Connection>>,
    routes: BTreeMap<PaneId, Sender>,
    pending: BTreeMap<PaneId, Pending>,
}

impl Requests {
    #[cfg(test)]
    pub(crate) fn counts(&self) -> (usize, usize) { (self.routes.len(), self.pending.len()) }

    fn transfer(&mut self, pane: PaneId, dest: &mut Self) {
        if let Some(connection) = self.connections.remove(&pane) { dest.connections.insert(pane, connection); }
        if let Some(preview) = self.previews.remove(&pane) { dest.previews.insert(pane, preview); }
        if let Some(request) = self.pending.remove(&pane) { dest.pending.insert(pane, request); }
        let targets: Vec<_> = self.routes.iter().filter(|(_, r)| r.0.pane == pane).map(|(&id, _)| id).collect();
        for id in targets { dest.routes.insert(id, self.routes.remove(&id).unwrap()); }
    }

    pub(crate) fn cancel(&mut self, pane: PaneId) {
        self.connections.remove(&pane);
        self.previews.remove(&pane);
        if self.pending.remove(&pane).is_some() { self.routes.remove(&pane); }
        self.routes.retain(|_, request| request.0.pane != pane);
    }
}

impl App {
    pub(crate) fn viewer_connection(&mut self, pane: PaneId) -> std::sync::Weak<Connection> {
        let p = &self.panes[&pane];
        let connections = &mut self.viewer_requests.connections;
        if connections.get(&pane).is_some_and(|c| c.generation != p.generation) { connections.remove(&pane); }
        Arc::downgrade(connections.entry(pane).or_insert_with(|| Arc::new(Connection {
            owner: p.route.clone(), generation: p.generation, links: Default::default(),
        })))
    }

    pub(crate) fn open_remote_link(&mut self, viewer: PaneId, pane: PaneId, remote: String) {
        let view = &self.file_viewers[&viewer];
        let Some(connection) = view.connection.upgrade().filter(|c| view.remote_generation == Some(c.generation)
            && self.panes.get(&pane).is_none_or(|p| p.generation == c.generation)) else {
            return self.toast(crate::i18n::t("the connection is closed").into(), crate::app::TOAST);
        };
        let target = self.open_view(remote.rsplit('/').next().unwrap_or_default().into(), "", None);
        if let Some(crate::file_viewer::SavedFile::Remote { profile, host, transient, .. }) = self.saved_files.get(&viewer).cloned() {
            self.saved_files.insert(target, crate::file_viewer::SavedFile::Remote { profile, host, transient, path: remote.clone() });
        }
        let request = Arc::new(Request {
            connection: Arc::downgrade(&connection), pane, remote, generation: connection.generation,
            owner: connection.owner.clone(), target: self.panes[&target].route.clone(), state: Mutex::new(State::Waiting),
        });
        self.viewer_requests.pending.insert(target, Pending(request.clone()));
        connection.links.lock().unwrap().push((target, Sender(request)));
        if self.panes.contains_key(&pane) { self.poll_viewer_requests(); } else { wake(&connection.owner); }
    }

    pub(crate) fn wait_viewer_document(&mut self, pane: PaneId, target: PaneId, remote: String) {
        let request = Arc::new(Request {
            connection: self.viewer_connection(pane), pane, remote, generation: self.panes[&pane].generation,
            owner: self.panes[&pane].route.clone(), target: self.panes[&target].route.clone(),
            state: Mutex::new(State::Waiting),
        });
        self.viewer_requests.pending.insert(target, Pending(request.clone()));
        self.viewer_requests.routes.insert(target, Sender(request));
    }

    pub(crate) fn request_viewer_document(&mut self, pane: PaneId, target: PaneId, remote: String) {
        self.remember_viewer_source(target, &Source::Remote { pane, path: remote.clone() });
        self.wait_viewer_document(pane, target, remote);
        self.start_viewer_reads(pane);
    }

    pub(crate) fn start_viewer_reads(&mut self, pane: PaneId) {
        let mut reads = Vec::new();
        for (&target, Sender(request)) in &self.viewer_requests.routes {
            if request.pane != pane { continue; }
            let mut state = request.state.lock().unwrap();
            if matches!(*state, State::Waiting) {
                *state = State::Reading;
                reads.push(FileRequest::View { remote: request.remote.clone(), preview: false, target: Some(target) });
            }
        }
        for request in reads { self.push(crate::app::Effect::Files { pane, request }); }
    }

    pub(crate) fn move_viewer_requests(&mut self, pane: PaneId, dest: &mut App) {
        self.viewer_requests.transfer(pane, &mut dest.viewer_requests);
    }

    pub(crate) fn viewer_reply(&mut self, pane: PaneId, target: PaneId, remote: &str, result: ViewerResult) {
        let requests = &self.viewer_requests;
        let Some(request) = requests.routes.get(&target).map(|r| &r.0).or_else(|| requests.pending.get(&target).map(|r| &r.0)) else { return };
        if request.pane != pane || request.remote != remote { return; }
        let mut state = request.state.lock().unwrap();
        if !matches!(*state, State::Reading) { return; }
        *state = State::Ready(result);
        drop(state);
        if !requests.routes.contains_key(&target) { wake(&request.owner); }
        if !requests.pending.contains_key(&target) { wake(&request.target); }
        self.poll_viewer_requests();
    }

    pub(crate) fn poll_viewer_requests(&mut self) {
        let mut reads = Vec::new();
        for (&pane, connection) in &self.viewer_requests.connections {
            for (target, sender) in connection.links.lock().unwrap().drain(..) {
                if self.panes.get(&pane).is_none_or(|p| p.generation != connection.generation) { continue; }
                let mut state = sender.0.state.lock().unwrap();
                if !matches!(*state, State::Waiting) { continue; }
                *state = State::Reading;
                drop(state);
                reads.push((pane, target, sender.0.remote.clone()));
                self.viewer_requests.routes.insert(target, sender);
            }
        }
        for (pane, target, remote) in reads {
            self.push(crate::app::Effect::Files { pane, request: FileRequest::View { remote, preview: false, target: Some(target) } });
        }
        self.viewer_requests.routes.retain(|_, request| matches!(*request.0.state.lock().unwrap(), State::Waiting | State::Reading));
        let mut ready = Vec::new();
        self.viewer_requests.pending.retain(|&id, Pending(request)| {
            let mut state = request.state.lock().unwrap();
            if !matches!(*state, State::Ready(_)) { return true; }
            if let State::Ready(result) = std::mem::replace(&mut *state, State::Done) {
                ready.push((id, request.clone(), result));
            }
            false
        });
        for (id, request, result) in ready {
            let source = Source::Remote { pane: request.pane, path: request.remote.clone() };
            let result = if result.is_ok() && request.connection.upgrade().is_none() {
                Err(crate::i18n::t("the connection is closed").into())
            } else { result };
            self.file_view_loaded(source, result, None, Some(id));
            if let Some(view) = self.file_viewers.get_mut(&id) {
                view.remote_generation = Some(request.generation);
                view.connection = request.connection.clone();
            }
        }
    }
}
