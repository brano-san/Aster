use aster_platform::Pty;
use crossbeam_channel::{bounded, Receiver, Sender};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub struct Stop {
    pty: Option<std::sync::Weak<dyn Pty>>,
    stopped: AtomicBool,
    pub publishing: Mutex<()>,
    notify: Sender<()>,
    pub cancelled: Receiver<()>,
}

impl Stop {
    pub fn new(pty: &Arc<dyn Pty>) -> Arc<Self> {
        let (notify, cancelled) = bounded(1);
        Arc::new(Self {
            pty: pty.output_may_stay_open().then(|| Arc::downgrade(pty)),
            stopped: AtomicBool::new(false), publishing: Mutex::new(()), notify, cancelled,
        })
    }

    pub fn cancel(&self) {
        if self.stopped.swap(true, Ordering::AcqRel) { return; }
        let _ = self.notify.try_send(());
        if let Some(pty) = self.pty.as_ref().and_then(std::sync::Weak::upgrade) { pty.wake_host_reader(); }
    }

    pub fn stopped(&self) -> bool { self.stopped.load(Ordering::Acquire) }

    pub fn ready(&self) -> bool {
        let Some(pty) = &self.pty else { return !self.stopped() };
        while !self.stopped() {
            let Some(pty) = pty.upgrade() else { return false };
            match pty.host_readable() {
                Ok(true) => return !self.stopped(),
                Ok(false) => continue,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        false
    }
}

pub struct Lifetime {
    pub stop: Arc<Stop>,
    pub _alive: Sender<()>,
}

impl Drop for Lifetime {
    fn drop(&mut self) { self.stop.cancel(); }
}
