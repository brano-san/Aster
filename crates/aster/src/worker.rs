use crossbeam_channel::{bounded, Sender};
use std::io;

#[cfg(test)]
thread_local! {
    static FAIL_AFTER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub fn fail_after(count: usize) { FAIL_AFTER.set(Some(count)); }

pub fn spawn(name: impl Into<String>, work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    #[cfg(test)]
    if let Some(left) = FAIL_AFTER.get() {
        FAIL_AFTER.set(left.checked_sub(1));
        if left == 0 { return Err(io::Error::other("thread unavailable")); }
    }
    std::thread::Builder::new().name(name.into()).spawn(work).map(|_| ())
}

type Task = Box<dyn FnOnce() + Send>;

pub struct Worker(Sender<Task>);

impl Worker {
    pub fn prepare(name: String) -> io::Result<Self> {
        let (sender, receiver) = bounded::<Task>(1);
        spawn(name, move || {
            if let Ok(task) = receiver.recv() { task(); }
        })?;
        Ok(Self(sender))
    }

    pub fn run(self, task: impl FnOnce() + Send + 'static) {
        let _ = self.0.send(Box::new(task));
    }
}
