use std::io;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};

pub const LIMIT: usize = 4 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;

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
}

pub struct Publisher(Arc<Shared>);
pub struct Subscriber(Arc<Shared>);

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
        if state.closed { return false; }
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
}

impl Drop for Publisher {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().closed = true;
        self.0.ready.notify_one();
    }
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
            state.bytes -= bytes.len();
            let large = (state.spill.is_empty() && state.spill.capacity() > CHUNK * 2).then(|| std::mem::take(&mut state.spill));
            drop(state);
            drop(large);
            write(bytes)?;
        }
    }
}

impl Drop for Subscriber {
    fn drop(&mut self) { self.0.state.lock().unwrap().closed = true; }
}

#[cfg(test)]
#[path = "../test/host_backlog.rs"]
mod tests;
