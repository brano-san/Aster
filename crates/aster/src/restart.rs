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
pub struct Layout(pub Vec<(u64, HashSet<u64>, WindowState)>);

#[derive(Default)]
pub struct Revision {
    current: u64,
    saved: Option<Layout>,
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
        self.saved.take().map(|saved| saved == now())
    }

    pub fn cancel(&mut self) {
        self.check();
        self.saved = None;
    }
}

#[cfg(test)]
#[path = "../test/restart.rs"]
mod tests;
