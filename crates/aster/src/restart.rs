use aster_core::session::{SessionState, WindowState};
use std::collections::HashSet;
use std::io;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct FinalSave(Arc<Mutex<Option<SessionState>>>);

impl FinalSave {
    pub fn capture(last: Option<&Self>, state: impl FnOnce() -> SessionState) -> Self {
        last.cloned().unwrap_or_else(|| Self(Arc::new(Mutex::new(Some(state())))))
    }

    pub fn for_restart(last: Option<&Self>, live: bool, pending: bool, state: impl FnOnce() -> SessionState) -> Option<Self> {
        if !live && (last.is_some() || !pending) { return last.cloned(); }
        Some(Self::capture(None, state))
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
        state.closed = app.session_snapshot().closed;
        for tab in &mut state.closed { strip_output(&mut tab.root); }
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
