use crate::update::Restart;
use aster_core::session::{SessionState, WindowState};
use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Default)]
pub enum Phase {
    #[default]
    Running,
    Preparing,
    Waiting(Restart, PathBuf, Instant),
    Restarting,
    Uninstalling,
}

impl Phase {
    pub fn running(&self) -> bool { matches!(self, Self::Running) }

    pub fn restarting(&self) -> bool { matches!(self, Self::Restarting) }

    pub fn leaving(&self) -> bool { matches!(self, Self::Restarting | Self::Uninstalling) }

    pub fn prepare(&mut self) {
        if !self.leaving() { *self = Self::Preparing; }
    }

    pub fn cancel(&mut self) {
        if !self.leaving() { *self = Self::Running; }
    }

    pub fn take_wait(&mut self) -> Option<(Restart, PathBuf, Instant)> {
        match std::mem::replace(self, Self::Preparing) {
            Self::Waiting(cause, exe, deadline) => Some((cause, exe, deadline)),
            other => {
                *self = other;
                None
            }
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        if let Self::Waiting(_, _, deadline) = self { Some(*deadline) } else { None }
    }
}

#[derive(Default)]
pub struct Closing(Option<WindowState>);

impl Closing {
    pub fn begin(&mut self, app: &mut aster_core::app::App) -> bool {
        if self.started() { return false; }
        self.0 = Some(app.take_closing_snapshot().unwrap_or_else(|| app.session_snapshot()));
        true
    }

    pub fn started(&self) -> bool { self.0.is_some() }

    pub fn snapshot(&self) -> WindowState { self.0.clone().unwrap_or_default() }

    pub fn take(&mut self) -> WindowState { self.0.as_mut().map(std::mem::take).unwrap_or_default() }
}

#[derive(Clone)]
pub struct FinalSave(Arc<Mutex<Option<SessionState>>>);

impl FinalSave {
    pub fn new(state: SessionState) -> Self { Self(Arc::new(Mutex::new(Some(state)))) }

    pub fn for_restart(last: Option<&Self>, open: bool, pending: bool, state: impl FnOnce() -> SessionState) -> Option<Self> {
        if !open && (last.is_some() || !pending) { return last.cloned(); }
        Some(Self::new(state()))
    }

    pub fn commit(&self, write: impl FnOnce(&mut SessionState) -> io::Result<()>) -> io::Result<()> {
        let mut slot = self.0.lock().unwrap();
        if let Some(state) = slot.as_mut() {
            write(state)?;
            *slot = None;
        }
        Ok(())
    }
}

#[derive(Default, PartialEq)]
pub struct Layout(pub Vec<(u64, HashSet<u64>, WindowState)>, pub bool);

pub fn checkpoint(app: &aster_core::app::App, history: bool) -> WindowState {
    let mut state = app.session_checkpoint();
    if history {
        let full = app.session_snapshot();
        state.closed = full.closed;
        for (workspace, saved) in state.workspaces.iter_mut().zip(full.workspaces) {
            workspace.closed = saved.closed;
        }
        for tab in state.closed.iter_mut().chain(state.workspaces.iter_mut().flat_map(|w| &mut w.closed)) {
            strip_output(&mut tab.root);
        }
    }
    state
}

fn strip_output(node: &mut aster_core::session::NodeState) {
    use aster_core::session::NodeState;
    match node {
        NodeState::Pane(pane) => pane.buffer = Vec::new(),
        NodeState::Split { a, b, .. } => { strip_output(a); strip_output(b); }
        NodeState::Viewer { .. } => {}
    }
}

#[derive(Default)]
pub struct Revision {
    current: u64,
    saved: Option<Layout>,
    confirmed: std::collections::HashMap<u64, HashSet<u64>>,
}

impl Revision {
    pub fn check(&mut self) -> u64 {
        self.current += 1;
        self.current
    }

    pub fn current(&self, revision: u64) -> bool { self.current == revision }

    pub fn begin(&mut self, layout: Layout) -> u64 {
        self.saved = Some(layout);
        self.check()
    }

    pub fn confirm(&mut self, revision: u64, now: impl FnOnce() -> Layout) -> Option<bool> {
        if !self.current(revision) { return None; }
        self.saved.take().map(|saved| {
            if saved != now() { return false; }
            self.confirmed = saved.0.into_iter().map(|(window, panes, _)| (window, panes)).collect();
            true
        })
    }

    pub fn take_confirmed(&mut self, id: u64) -> HashSet<u64> {
        self.confirmed.remove(&id).unwrap_or_default()
    }

    pub fn cancel(&mut self) {
        self.check();
        self.saved = None;
    }
}

#[cfg(test)]
#[path = "../test/restart.rs"]
mod tests;
