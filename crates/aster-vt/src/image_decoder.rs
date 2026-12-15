use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

type Work = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct State {
    running: bool,
    queue: VecDeque<Work>,
    #[cfg(test)]
    idle: Option<mpsc::Sender<bool>>,
    #[cfg(test)]
    expire: bool,
}

#[derive(Default, Clone)]
pub(crate) struct Decoder(Arc<(Mutex<State>,Condvar)>);

pub(crate) struct Request<T> {
    result: mpsc::Receiver<T>,
    cancel: Arc<AtomicBool>,
}

impl<T> Request<T> {
    pub(crate) fn wait(self, timeout: Duration) -> Option<T> {
        let result = self.result.recv_timeout(timeout).ok();
        self.cancel.store(true, Ordering::Release);
        result
    }
}

fn wait_for_work<'a>(ready: &Condvar, state: std::sync::MutexGuard<'a,State>) -> std::sync::MutexGuard<'a,State> {
    #[cfg(test)]
    if let Some(idle) = &state.idle {
        let _ = idle.send(true);
        return ready.wait_while(state,|s| s.queue.is_empty() && !s.expire).unwrap();
    }
    ready.wait_timeout_while(state,Duration::from_millis(250),|s| s.queue.is_empty()).unwrap().0
}

impl Decoder {
    pub(crate) fn submit<T: Send + 'static>(&self, decode: impl FnOnce(&AtomicBool) -> T + Send + 'static) -> Request<T> {
        let (send, result) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let work: Work = Box::new(move || {
            if !flag.load(Ordering::Acquire) { let _ = send.send(decode(&flag)); }
        });
        let mut state = self.0.0.lock().unwrap();
        if state.running {
            if state.queue.len() == 2 { state.queue.pop_front(); }
            state.queue.push_back(work);
            self.0.1.notify_one();
        } else {
            state.running = true;
            let shared = self.clone();
            if std::thread::Builder::new().name("aster-image-decode".into()).spawn(move || {
                let mut next = work;
                loop {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(next));
                    let (lock,ready) = &*shared.0;
                    let state = lock.lock().unwrap();
                    let mut state = if state.queue.is_empty() && Arc::strong_count(&shared.0) > 1 {
                        wait_for_work(ready,state)
                    } else { state };
                    if let Some(work) = state.queue.pop_front() { next = work; }
                    else {
                        state.running = false;
                        #[cfg(test)]
                        if let Some(idle) = &state.idle { let _ = idle.send(false); }
                        break;
                    }
                }
            }).is_err() { state.running = false; }
        }
        Request { result, cancel }
    }
}

#[cfg(test)]
#[path = "../test/image_decoder.rs"]
mod tests;
