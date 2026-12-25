use std::io;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub const LIMIT: usize = 4 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;
const PACED: usize = 1024 * 1024;
const PACE_STEP: Duration = Duration::from_millis(50);
pub const STALLED_STEPS: u32 = 100;

#[derive(Default)]
struct State {
    blocks: VecDeque<Arc<[u8]>>,
    spill: VecDeque<u8>,
    bytes: usize,
    closed: bool,
    overflow: bool,
    login: bool,
}

#[derive(Default)]
pub struct Control {
    revoked: std::sync::atomic::AtomicBool,
    abort: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Control {
    pub fn revoked(&self) -> bool { self.revoked.load(std::sync::atomic::Ordering::Acquire) }

    pub fn revoke(&self) {
        self.revoked.store(true, std::sync::atomic::Ordering::Release);
        let abort = self.abort.lock().unwrap().take();
        if let Some(abort) = abort { abort(); }
    }
}

#[derive(Default)]
struct Shared {
    control: Arc<Control>,
    state: Mutex<State>,
    ready: Condvar,
    space: Condvar,
}

impl Shared {
    fn close(&self) {
        self.state.lock().unwrap().closed = true;
        self.ready.notify_one();
        self.space.notify_one();
    }
}

pub struct Publisher(Arc<Shared>);
pub struct Subscriber(Arc<Shared>);
pub struct Lag(Arc<Shared>);

impl Lag {
    pub fn wait(&self, stalled: u32, cancelled: impl Fn() -> bool) {
        let mut state = self.0.state.lock().unwrap();
        let mut idle = 0;
        while state.bytes > PACED && !state.closed && !cancelled() {
            let before = state.bytes;
            let (next, step) = self.0.space.wait_timeout(state, PACE_STEP).unwrap();
            state = next;
            if state.bytes < before { idle = 0; } else if step.timed_out() { idle += 1; }
            if idle == stalled {
                state.overflow = true;
                drop(state);
                return self.0.control.revoke();
            }
        }
    }
}

pub fn subscribe() -> (Publisher, Subscriber) {
    let queue = Arc::new(Shared::default());
    (Publisher(queue.clone()), Subscriber(queue))
}

impl Publisher {
    pub fn control(&self, abort: Box<dyn FnOnce() + Send>) -> Arc<Control> {
        *self.0.control.abort.lock().unwrap() = Some(abort);
        self.0.control.clone()
    }

    pub fn login_complete(&self) {
        self.0.state.lock().unwrap().login = true;
        self.0.ready.notify_one();
    }

    pub fn push(&self, bytes: &Arc<[u8]>) -> bool {
        let mut state = self.0.state.lock().unwrap();
        if state.closed || state.overflow { return false; }
        if bytes.is_empty() { return true; }
        if bytes.len() > LIMIT - state.bytes {
            state.overflow = true;
            drop(state);
            self.0.control.revoke();
            return false;
        }
        let notify = state.bytes == 0;
        state.bytes += bytes.len();
        if state.blocks.len() < 64 && state.spill.is_empty() {
            state.blocks.push_back(bytes.clone());
        } else {
            state.spill.extend(bytes.iter().copied());
        }
        drop(state);
        if notify { self.0.ready.notify_one(); }
        true
    }

    pub fn lag(&self) -> Option<Lag> {
        (self.0.state.lock().unwrap().bytes > PACED).then(|| Lag(self.0.clone()))
    }
}

impl Drop for Publisher {
    fn drop(&mut self) { self.0.close(); }
}

impl Subscriber {
    pub fn drain(&self, mut write: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<bool> {
        let mut buffer = Vec::new();
        loop {
            let state = self.0.state.lock().unwrap();
            let mut state = self.0.ready.wait_while(state, |s| s.bytes == 0 && !s.closed && !s.login).unwrap();
            if std::mem::take(&mut state.login) {
                drop(state);
                write(&[])?;
                continue;
            }
            if state.bytes == 0 { return Ok(!state.overflow); }
            let block = state.blocks.pop_front();
            let bytes = match &block {
                Some(shared) => shared.as_ref(),
                None => {
                    let take = state.spill.len().min(CHUNK);
                    buffer.clear();
                    buffer.extend(state.spill.drain(..take));
                    &buffer[..]
                }
            };
            let lagged = state.bytes > PACED;
            state.bytes -= bytes.len();
            let caught_up = lagged && state.bytes <= PACED;
            let large = (state.spill.is_empty() && state.spill.capacity() > CHUNK * 2).then(|| std::mem::take(&mut state.spill));
            drop(state);
            drop(large);
            if caught_up { self.0.space.notify_one(); }
            write(bytes)?;
        }
    }
}

impl Drop for Subscriber {
    fn drop(&mut self) { self.0.close(); }
}

#[cfg(test)]
#[path = "../test/host_backlog.rs"]
mod tests;
