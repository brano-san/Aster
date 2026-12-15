use crate::app::App;
use crate::file_viewer::{Document, Source};
use crate::files::FileRequest;
use crate::panes::PaneId;
use std::collections::BTreeMap;
use std::sync::{Arc, mpsc};

type ViewerResult = std::result::Result<Arc<Document>, String>;

struct Route {
    pane: PaneId,
    remote: String,
    reply: Option<mpsc::Sender<ViewerResult>>,
    target: crate::terminal_events::Route,
}

impl Route {
    fn wake(&self) {
        let wake = self.target.read().unwrap().1.clone();
        wake();
    }
}

impl Drop for Route {
    fn drop(&mut self) {
        if let Some(reply) = self.reply.take() {
            if reply.send(Err(crate::i18n::t("the connection is closed").into())).is_ok() { self.wake(); }
        }
    }
}

struct Pending {
    source: Source,
    reply: mpsc::Receiver<ViewerResult>,
}

#[derive(Default)]
pub(crate) struct Requests {
    routes: BTreeMap<PaneId, Route>,
    pending: BTreeMap<PaneId, Pending>,
}

impl Requests {
    fn transfer(&mut self, pane: PaneId, dest: &mut Self) {
        if let Some(request) = self.pending.remove(&pane) { dest.pending.insert(pane, request); }
        let targets: Vec<_> = self.routes.iter().filter(|(_, r)| r.pane == pane).map(|(&id, _)| id).collect();
        for id in targets { dest.routes.insert(id, self.routes.remove(&id).unwrap()); }
    }

    pub(crate) fn cancel(&mut self, pane: PaneId) {
        if self.pending.remove(&pane).is_some() { self.routes.remove(&pane); }
        self.routes.retain(|_, request| request.pane != pane);
    }
}

impl App {
    pub(crate) fn request_viewer_document(&mut self, pane: PaneId, target: PaneId, remote: String) {
        let source = Source::Remote { pane, path: remote.clone() };
        self.remember_viewer_source(target, &source);
        let (tx, rx) = mpsc::channel();
        self.viewer_requests.pending.insert(target, Pending { source, reply: rx });
        self.viewer_requests.routes.insert(target, Route { pane, remote: remote.clone(), reply: Some(tx), target: self.panes[&target].route.clone() });
        self.push(crate::app::Effect::Files { pane, request: FileRequest::View { remote, preview: false, target: Some(target) } });
    }

    pub(crate) fn move_viewer_requests(&mut self, pane: PaneId, dest: &mut App) {
        if let Some(source) = self.waiting_file_views.remove(&pane) {
            self.cancel_waiting_viewer(pane, source);
        }
        self.viewer_requests.transfer(pane, &mut dest.viewer_requests);
    }

    pub(crate) fn viewer_reply(&mut self, pane: PaneId, target: PaneId, remote: &str, result: ViewerResult) {
        if !self.viewer_requests.routes.get(&target).is_some_and(|r| r.pane == pane && r.remote == remote) { return; }
        let mut route = self.viewer_requests.routes.remove(&target).unwrap();
        if route.reply.take().unwrap().send(result).is_ok() {
            if self.viewer_requests.pending.contains_key(&target) { self.poll_viewer_requests(); }
            else { route.wake(); }
        }
    }

    pub(crate) fn poll_viewer_requests(&mut self) {
        let mut ready = Vec::new();
        self.viewer_requests.pending.retain(|&id, request| {
            let result = match request.reply.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Disconnected) => Err(crate::i18n::t("the connection is closed").into()),
                Err(mpsc::TryRecvError::Empty) => return true,
            };
            ready.push((id, request.source.clone(), result));
            false
        });
        for (id, source, result) in ready {
            self.file_view_loaded(source, result, None, Some(id));
        }
    }
}
