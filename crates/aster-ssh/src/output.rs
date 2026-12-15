use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use tokio::sync::Notify;

#[derive(Default)]
pub(crate) struct Flow {
    wake: Notify,
    closed: AtomicBool,
}

#[derive(Default)]
pub struct OutputDrain(pub(crate) Arc<Flow>);

impl OutputDrain {
    pub fn dequeued(&self) { self.0.wake.notify_one(); }
}

impl Drop for OutputDrain {
    fn drop(&mut self) {
        self.0.closed.store(true, Ordering::Release);
        self.dequeued();
    }
}

impl Flow {
    pub async fn ready(&self, out: &crossbeam_channel::Sender<Vec<u8>>) -> bool {
        loop {
            let changed = self.wake.notified();
            if self.closed.load(Ordering::Acquire) { return false; }
            if out.len() < 64 { return true; }
            changed.await;
        }
    }
}
