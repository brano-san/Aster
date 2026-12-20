use super::{Request, Sensitive, VaultIssue};
use crossbeam_channel::{Receiver, Sender};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

const KEY_LIMIT: u64 = 2 * 1024 * 1024;

type ReadKey = Box<dyn FnOnce(&AtomicBool) -> Option<Sensitive> + Send>;

pub(super) struct Import {
    pub request: Request,
    pub cancel: Receiver<()>,
    pub read: ReadKey,
    pub tx: Sender<Request>,
}

impl Import {
    pub fn reject(request: Request, issue: VaultIssue) {
        match request {
            Request::Manage(_, password, done) => {
                drop(password.map(Sensitive::new));
                done(Err(issue));
            }
            Request::Use(_, password, _, done) => {
                drop(password.map(Sensitive::new));
                done(Err(issue));
            }
            _ => unreachable!(),
        }
    }
}

#[derive(Default)]
pub(super) struct Reader {
    busy: bool,
    pending: Option<(Request, Receiver<()>, Arc<AtomicBool>)>,
}

fn closed(cancel: &Receiver<()>) -> bool {
    cancel.try_recv().is_err_and(|e| e.is_disconnected())
}

impl Reader {
    pub fn start(&mut self, job: Import) {
        let Import { request, cancel, read, tx } = job;
        if self.busy || closed(&cancel) {
            Import::reject(request, VaultIssue::ImportFailed);
            return;
        }
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = stopped.clone();
        let receiver = cancel.clone();
        let task = thread::Builder::new().name("aster-key-import".into()).spawn(move || {
            let value = if closed(&receiver) { None } else { read(&flag) };
            let _ = tx.send(Request::Imported(value));
        });
        if task.is_err() {
            Import::reject(request, VaultIssue::Unavailable);
            return;
        }
        self.busy = true;
        self.pending = Some((request, cancel, stopped));
    }

    pub fn window_closed(&self) -> Option<&Receiver<()>> {
        self.pending.as_ref().map(|(_, cancel, _)| cancel)
    }

    pub fn cancel(&mut self) {
        if let Some((request, _, stopped)) = self.pending.take() {
            stopped.store(true, Ordering::Release);
            Import::reject(request, VaultIssue::ImportFailed);
        }
    }

    pub fn finish(&mut self, value: Option<Sensitive>) -> Option<(Request, Sensitive)> {
        self.busy = false;
        let (request, cancel, _) = self.pending.take()?;
        if let Some(value) = value.filter(|_| !closed(&cancel)) {
            return Some((request, value));
        }
        Import::reject(request, VaultIssue::ImportFailed);
        None
    }
}

pub(super) fn read_key(path: &Path, stopped: &AtomicBool) -> Option<Sensitive> {
    let valid = |m: std::fs::Metadata| m.is_file() && m.len() <= KEY_LIMIT && !stopped.load(Ordering::Acquire);
    if !valid(std::fs::metadata(path).ok()?) { return None; }
    #[cfg(target_os = "linux")]
    let file = aster_platform_linux::open_key_file(path).ok()?;
    #[cfg(not(target_os = "linux"))]
    let file = std::fs::File::open(path).ok()?;
    if !valid(file.metadata().ok()?) { return None; }
    read_limited(file, stopped)
}

fn read_limited(input: impl Read, stopped: &AtomicBool) -> Option<Sensitive> {
    let mut text = Sensitive::new(String::with_capacity(KEY_LIMIT as usize + 1));
    input.take(KEY_LIMIT + 1).read_to_string(&mut text).ok()?;
    (text.len() <= KEY_LIMIT as usize && !stopped.load(Ordering::Acquire) && !text.trim().is_empty()).then_some(text)
}

#[cfg(test)]
#[path = "../test/key_import.rs"]
mod tests;
