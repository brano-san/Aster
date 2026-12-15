use aster_vt::archive::Snapshot;
use crossbeam_channel::{bounded, Sender};
use std::io;
use std::sync::{Arc, Mutex, Weak};

struct Reveal {
    snapshot: Weak<Snapshot>,
    line: usize,
    post: Box<dyn FnOnce(io::Result<String>) + Send>,
}

#[derive(Default)]
pub struct Worker {
    pending: Arc<Mutex<Option<Reveal>>>,
    wake: Option<Sender<()>>,
}

impl Worker {
    fn start(&mut self) -> io::Result<()> {
        let pending = self.pending.clone();
        let (wake, ready) = bounded(1);
        std::thread::Builder::new().name("aster-archive".into()).spawn(move || {
            while ready.recv().is_ok() {
                let task = pending.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(task) = task {
                    if let Some(snapshot) = task.snapshot.upgrade() {
                        (task.post)(aster_core::archive_search::context(&snapshot, task.line));
                    }
                }
            }
        })?;
        self.wake = Some(wake);
        Ok(())
    }

    pub fn submit(&mut self, snapshot: Arc<Snapshot>, line: usize, post: impl FnOnce(io::Result<String>) + Send + 'static) {
        if self.wake.is_none() {
            if let Err(error) = self.start() { return post(Err(error)); }
        }
        let task = Reveal { snapshot: Arc::downgrade(&snapshot), line, post: Box::new(post) };
        let old = self.pending.lock().unwrap_or_else(|e| e.into_inner()).replace(task);
        drop(old);
        if let Err(crossbeam_channel::TrySendError::Disconnected(())) = self.wake.as_ref().unwrap().try_send(()) {
            self.wake = None;
            let task = self.pending.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(task) = task { (task.post)(Err(io::ErrorKind::BrokenPipe.into())); }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

#[cfg(test)]
#[path = "../test/archive_reveal.rs"]
mod tests;
