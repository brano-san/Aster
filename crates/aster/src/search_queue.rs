use aster_platform::WindowId;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};

struct State<T> {
    jobs: HashMap<WindowId, VecDeque<T>>,
    ready: VecDeque<WindowId>,
    closed: bool,
}

struct Pool<T> {
    process: Box<dyn Fn(WindowId, T) + Send + Sync>,
    state: Mutex<State<T>>,
    work: Condvar,
}

pub struct Queue<T> {
    pool: Arc<Pool<T>>,
    second: bool,
}

pub fn start<T: Send + 'static>(process: impl Fn(WindowId, T) + Send + Sync + 'static) -> std::io::Result<Queue<T>> {
    let pool = Arc::new(Pool {
        process: Box::new(process),
        state: Mutex::new(State { jobs: HashMap::new(), ready: VecDeque::new(), closed: false }),
        work: Condvar::new(),
    });
    pool.spawn()?;
    Ok(Queue { pool, second: false })
}

impl<T: Send + 'static> Queue<T> {
    pub fn cancel(&self, id: WindowId) {
        let mut state = self.pool.state.lock().unwrap();
        let pending = state.jobs.get_mut(&id).map(std::mem::take);
        if let Some(position) = state.ready.iter().position(|&ready| ready == id) {
            state.ready.remove(position);
            state.jobs.remove(&id);
        }
        drop(state);
        drop(pending);
    }

    pub fn send(&mut self, id: WindowId, request: T) {
        let mut state = self.pool.state.lock().unwrap();
        let first = !state.jobs.contains_key(&id);
        let queue = state.jobs.entry(id).or_default();
        let previous = queue.iter().position(|old| std::mem::discriminant(old) == std::mem::discriminant(&request)).and_then(|i| queue.remove(i));
        queue.push_back(request);
        if !first {
            drop(state);
            drop(previous);
            return;
        }
        state.ready.push_back(id);
        let overlap = state.jobs.len() > 1;
        drop(state);
        self.pool.work.notify_one();
        if overlap && !self.second {
            match self.pool.spawn() {
                Ok(()) => self.second = true,
                Err(error) => tracing::warn!("second search worker: {error}"),
            }
        }
    }
}

impl<T> Drop for Queue<T> {
    fn drop(&mut self) {
        self.pool.state.lock().unwrap().closed = true;
        self.pool.work.notify_all();
    }
}

impl<T: Send + 'static> Pool<T> {
    fn spawn(self: &Arc<Self>) -> std::io::Result<()> {
        let pool = self.clone();
        std::thread::Builder::new().name("aster-search-sessions".into()).spawn(move || {
            let mut state = pool.state.lock().unwrap();
            loop {
                let Some(id) = state.ready.pop_front() else {
                    if state.closed { break; }
                    state = pool.work.wait(state).unwrap();
                    continue;
                };
                let request = state.jobs.get_mut(&id).unwrap().pop_front().unwrap();
                drop(state);
                (pool.process)(id, request);
                state = pool.state.lock().unwrap();
                if state.jobs[&id].is_empty() { state.jobs.remove(&id); }
                else { state.ready.push_back(id); }
            }
        }).map(drop)
    }
}

#[cfg(test)]
#[path = "../test/search_queue.rs"]
mod tests;
