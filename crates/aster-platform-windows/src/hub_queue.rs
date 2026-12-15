use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
pub struct Delivery(AtomicUsize);

impl Delivery {
    pub fn post(&self, send: impl FnOnce() -> bool, fallback: impl FnOnce()) {
        if self.0.fetch_add(1, Ordering::AcqRel) == 0 && !send() { fallback(); }
    }

    pub fn drain(&self, mut next: impl FnMut(), signal: impl FnOnce()) {
        if self.0.load(Ordering::Acquire) == 0 { return; }
        for _ in 0..32 {
            next();
            if self.0.fetch_sub(1, Ordering::AcqRel) == 1 { return; }
        }
        signal();
    }
}

#[cfg(test)]
#[path = "../test/hub_queue.rs"]
mod tests;
