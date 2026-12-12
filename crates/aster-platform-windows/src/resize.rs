use std::io;
use std::sync::{Condvar, Mutex};

struct Resize {
    cols: u16,
    rows: u16,
    repaint: bool,
}

#[derive(Default)]
struct SignalState {
    pending: Option<Resize>,
    stopped: bool,
}

#[derive(Default)]
pub(crate) struct Signal {
    state: Mutex<SignalState>,
    wake: Condvar,
}

impl Signal {
    pub(crate) fn resize(&self, cols: u16, rows: u16, repaint: bool) {
        if let Ok(mut state) = self.state.lock() {
            if !state.stopped {
                let repaint = repaint || state.pending.as_ref().is_some_and(|size| size.repaint);
                state.pending = Some(Resize { cols, rows, repaint });
                self.wake.notify_one();
            }
        }
    }

    pub(crate) fn stop(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.stopped = true;
            self.wake.notify_one();
        }
    }

    fn next(&self) -> Option<Resize> {
        let mut state = self.wake.wait_while(self.state.lock().ok()?, |state| !state.stopped && state.pending.is_none()).ok()?;
        if state.stopped { None } else { state.pending.take() }
    }

    pub(crate) fn run(&self, mut apply: impl FnMut(u16, u16) -> io::Result<()>) -> io::Result<()> {
        while let Some(Resize { cols, rows, repaint }) = self.next() {
            if repaint {
                apply(if cols > 2 { cols - 1 } else { cols + 1 }, rows)?;
            }
            apply(cols, rows)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../test/resize.rs"]
mod tests;
