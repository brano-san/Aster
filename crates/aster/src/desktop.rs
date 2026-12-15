use crossbeam_channel::{Sender, unbounded};
use std::thread::{self, JoinHandle};

use std::sync::{Arc, Mutex, Weak};

type Job = Box<dyn FnOnce() + Send>;

pub struct Worker {
    jobs: Option<Sender<Job>>,
    refresh: std::cell::RefCell<Weak<Mutex<Option<Job>>>>,
    registration: std::cell::RefCell<Weak<Mutex<Option<Job>>>>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start() -> std::io::Result<Self> {
        let (jobs, queue) = unbounded::<Job>();
        let thread = thread::Builder::new().name("aster-desktop".into()).spawn(move || {
            for job in queue {
                job();
            }
        })?;
        Ok(Self { jobs: Some(jobs), refresh: Default::default(), registration: Default::default(), thread: Some(thread) })
    }

    pub fn launcher(&self, refresh: bool, job: impl FnOnce() + Send + 'static) {
        if !refresh { return self.send(job); }
        self.coalesce(&self.refresh, job);
    }

    pub fn registration(&self, job: impl FnOnce() + Send + 'static) {
        self.coalesce(&self.registration, job);
    }

    fn coalesce(&self, latest: &std::cell::RefCell<Weak<Mutex<Option<Job>>>>, job: impl FnOnce() + Send + 'static) {
        if let Some(slot) = latest.borrow().upgrade() {
            let mut pending = slot.lock().unwrap();
            if pending.is_some() {
                *pending = Some(Box::new(job));
                return;
            }
        }
        let slot = Arc::new(Mutex::new(Some(Box::new(job) as Job)));
        let weak = Arc::downgrade(&slot);
        self.enqueue(move || {
            let pending = slot.lock().unwrap().take();
            if let Some(run) = pending { run(); }
        });
        latest.replace(weak);
    }

    pub fn send(&self, job: impl FnOnce() + Send + 'static) {
        self.refresh.replace(Weak::new());
        self.registration.replace(Weak::new());
        self.enqueue(job);
    }

    fn enqueue(&self, job: impl FnOnce() + Send + 'static) {
        if self.jobs.as_ref().is_some_and(|jobs| jobs.send(Box::new(job)).is_err()) {
            tracing::warn!("desktop worker is unavailable");
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[path = "../test/desktop.rs"]
mod tests;
