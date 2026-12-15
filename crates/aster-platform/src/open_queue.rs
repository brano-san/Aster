use std::io;
use std::sync::{Mutex, mpsc::{sync_channel, SyncSender, TrySendError}};

pub type Completion = Box<dyn FnOnce(io::Result<()>) + Send>;

struct Request {
    target: String,
    done: Completion,
}

pub struct Queue<T> {
    worker: Mutex<Option<SyncSender<Request>>>,
    initialize: fn() -> io::Result<T>,
    execute: fn(&str) -> io::Result<()>,
}

impl<T: 'static> Queue<T> {
    pub const fn new(initialize: fn() -> io::Result<T>, execute: fn(&str) -> io::Result<()>) -> Self {
        Self { worker: Mutex::new(None), initialize, execute }
    }

    fn start(&self) -> io::Result<SyncSender<Request>> {
        let (tx, rx) = sync_channel::<Request>(64);
        let init = self.initialize;
        let execute = self.execute;
        std::thread::Builder::new().name("aster-open".into()).spawn(move || {
            let mut context = None;
            for request in rx {
                if context.is_none() {
                    match init() {
                        Ok(ready) => context = Some(ready),
                        Err(error) => {
                            (request.done)(Err(error));
                            continue;
                        }
                    }
                }
                (request.done)(execute(&request.target));
            }
        })?;
        Ok(tx)
    }

    pub fn submit(&self, target: &str, done: Completion) {
        if target.is_empty() || target.contains('\0') {
            done(Err(io::ErrorKind::InvalidInput.into()));
            return;
        }
        let mut request = Request { target: target.to_owned(), done };
        let mut worker = self.worker.lock().unwrap();
        let error = loop {
            let sender = match worker.as_ref() {
                Some(sender) => sender,
                None => match self.start() {
                    Ok(sender) => worker.insert(sender),
                    Err(error) => break error,
                }
            };
            match sender.try_send(request) {
                Ok(()) => return,
                Err(TrySendError::Disconnected(retry)) => {
                    *worker = None;
                    request = retry;
                }
                Err(TrySendError::Full(rejected)) => {
                    request = rejected;
                    break io::ErrorKind::WouldBlock.into();
                }
            }
        };
        drop(worker);
        (request.done)(Err(error));
    }
}

#[cfg(test)]
#[path = "../test/open_queue.rs"]
mod tests;
