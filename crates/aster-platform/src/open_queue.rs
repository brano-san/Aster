use std::io;
use std::sync::{Mutex, mpsc::{sync_channel, SyncSender, TrySendError}};

pub type Completion = Box<dyn FnOnce(io::Result<()>) + Send>;

struct Request {
    start: Box<dyn FnOnce() -> io::Result<Option<std::process::Child>> + Send>,
    done: Completion,
}

type Running = (std::process::Child, Completion);

fn collect(active: &mut Vec<Running>) {
    let mut i = 0;
    while i < active.len() {
        let result = match active[i].0.try_wait() {
            Ok(None) => { i += 1; continue; }
            Ok(Some(status)) if status.success() => Ok(()),
            Ok(Some(status)) => Err(io::Error::other(status.to_string())),
            Err(error) => Err(error),
        };
        let (_, done) = active.swap_remove(i);
        done(result);
    }
}

pub fn launch(start: impl FnOnce() -> io::Result<Option<std::process::Child>> + Send + 'static, done: Completion) {
    static COMMANDS: Worker<()> = Worker::new(|| Ok(()));
    COMMANDS.launch(start, done);
}

pub struct Queue<T> {
    worker: Worker<T>,
    execute: fn(&str) -> io::Result<()>,
}

impl<T: 'static> Queue<T> {
    pub const fn new(initialize: fn() -> io::Result<T>, execute: fn(&str) -> io::Result<()>) -> Self {
        Self { worker: Worker::new(initialize), execute }
    }

    pub fn submit(&self, target: &str, done: Completion) {
        if target.is_empty() || target.contains('\0') {
            done(Err(io::ErrorKind::InvalidInput.into()));
            return;
        }
        let target = target.to_owned();
        let execute = self.execute;
        self.worker.launch(move || execute(&target).map(|_| None), done);
    }
}

struct Worker<T> {
    worker: Mutex<Option<SyncSender<Request>>>,
    initialize: fn() -> io::Result<T>,
}

impl<T: 'static> Worker<T> {
    const fn new(initialize: fn() -> io::Result<T>) -> Self { Self { worker: Mutex::new(None), initialize } }

    fn start(&self) -> io::Result<SyncSender<Request>> {
        let (tx, rx) = sync_channel::<Request>(64);
        let init = self.initialize;
        std::thread::Builder::new().name("aster-open".into()).spawn(move || {
            let mut context = None;
            let mut active = Vec::new();
            let tick = std::time::Duration::from_millis(100);
            loop {
                collect(&mut active);
                let request = if active.is_empty() {
                    let Ok(request) = rx.recv() else { break };
                    request
                } else {
                    match rx.recv_timeout(tick) {
                        Ok(request) => request,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(_) => {
                            while !active.is_empty() {
                                std::thread::sleep(tick);
                                collect(&mut active);
                            }
                            break;
                        }
                    }
                };
                if active.len() >= 64 {
                    (request.done)(Err(io::ErrorKind::WouldBlock.into()));
                    continue;
                }
                if context.is_none() {
                    match init() {
                        Ok(ready) => context = Some(ready),
                        Err(error) => {
                            (request.done)(Err(error));
                            continue;
                        }
                    }
                }
                match (request.start)() {
                    Ok(Some(child)) => active.push((child, request.done)),
                    Ok(None) => (request.done)(Ok(())),
                    Err(error) => (request.done)(Err(error)),
                }
            }
        })?;
        Ok(tx)
    }

    fn launch(&self, start: impl FnOnce() -> io::Result<Option<std::process::Child>> + Send + 'static, done: Completion) {
        let mut request = Request { start: Box::new(start), done };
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
