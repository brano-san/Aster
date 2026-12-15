use std::io;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Instant;

#[derive(Default)]
struct State {
    slots: usize,
    bytes: usize,
    closed: bool,
}

#[derive(Default)]
struct Capacity {
    state: Mutex<State>,
    available: Condvar,
    #[cfg(test)]
    waiting: Mutex<Option<mpsc::Sender<()>>>,
}

pub(super) struct Credit {
    capacity: Arc<Capacity>,
    bytes: usize,
}

impl Drop for Credit {
    fn drop(&mut self) {
        let mut state = self.capacity.state.lock().unwrap();
        state.slots += 1;
        state.bytes += self.bytes;
        self.capacity.available.notify_all();
    }
}

pub(super) struct Queue<T> {
    capacity: Arc<Capacity>,
    tx: mpsc::Sender<(T, Arc<Credit>)>,
}

pub(super) struct Reader<T> {
    capacity: Arc<Capacity>,
    pub messages: mpsc::Receiver<(T, Arc<Credit>)>,
}

pub(super) fn channel<T>(slots: usize) -> (Queue<T>, Reader<T>) {
    let (tx, messages) = mpsc::channel();
    let capacity = Arc::new(Capacity {
        state: Mutex::new(State { slots, bytes: super::MAX_FRAME, closed: false }),
        ..Default::default()
    });
    (Queue { capacity: capacity.clone(), tx }, Reader { capacity, messages })
}


impl<T> Queue<T> {
    pub fn interrupt(&self) -> impl FnOnce() + Send + 'static {
        let capacity = self.capacity.clone();
        move || {
            let _guard = capacity.state.lock().unwrap();
            capacity.available.notify_all();
        }
    }

    pub fn reserve(&self, bytes: usize, deadline: Instant, cancelled: impl Fn() -> bool) -> io::Result<Arc<Credit>> {
        self.reserve_with(bytes, deadline, cancelled, Instant::now, |state, left| {
            #[cfg(test)]
            if let Some(tx) = self.capacity.waiting.lock().unwrap().take() { let _ = tx.send(()); }
            let (next, timed) = self.capacity.available.wait_timeout(state, left).unwrap();
            if timed.timed_out() { Err(io::ErrorKind::TimedOut.into()) } else { Ok(next) }
        })
    }

    fn reserve_with<'a>(&'a self, bytes: usize, deadline: Instant, cancelled: impl Fn() -> bool, now: impl Fn() -> Instant,
        mut wait: impl FnMut(std::sync::MutexGuard<'a, State>, std::time::Duration) -> io::Result<std::sync::MutexGuard<'a, State>>) -> io::Result<Arc<Credit>> {
        if bytes > super::MAX_FRAME { return Err(io::ErrorKind::InvalidData.into()); }
        let mut state = self.capacity.state.lock().unwrap();
        loop {
            if state.closed || cancelled() { return Err(io::ErrorKind::BrokenPipe.into()); }
            if state.slots > 0 && state.bytes >= bytes {
                state.slots -= 1;
                state.bytes -= bytes;
                return Ok(Arc::new(Credit { capacity: self.capacity.clone(), bytes }));
            }
            let left = deadline.checked_duration_since(now()).filter(|left| !left.is_zero()).ok_or(io::ErrorKind::TimedOut)?;
            state = wait(state, left)?;
        }
    }

    pub fn send(&self, item: T, credit: Arc<Credit>) -> io::Result<()> {
        self.tx.send((item, credit)).map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}

impl<T> Drop for Reader<T> {
    fn drop(&mut self) {
        let mut state = self.capacity.state.lock().unwrap();
        state.closed = true;
        self.capacity.available.notify_all();
    }
}

#[cfg(test)]
#[path = "../test/host_input.rs"]
mod tests;
