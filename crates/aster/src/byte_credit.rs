use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

pub struct Credit {
    used: Arc<AtomicUsize>,
    bytes: usize,
}

impl Credit {
    pub fn reserve(used: &Arc<AtomicUsize>, bytes: usize, limit: usize) -> Option<Self> {
        let mut previous = used.load(Ordering::Relaxed);
        loop {
            let next = previous.checked_add(bytes).filter(|&n| n <= limit)?;
            match used.compare_exchange_weak(previous, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Some(Self { used: used.clone(), bytes }),
                Err(value) => previous = value,
            }
        }
    }
}

impl Drop for Credit {
    fn drop(&mut self) { self.used.fetch_sub(self.bytes, Ordering::Relaxed); }
}

#[cfg(test)]
#[path = "../test/byte_credit.rs"]
mod tests;
