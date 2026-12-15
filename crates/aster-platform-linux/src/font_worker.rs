use super::{fonts, Face, FontFile, Pair};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

type Wake = Arc<dyn Fn() + Send + Sync>;
type Faces = [Face; 2];

pub(super) enum Ready {
    Defaults { ui: Option<Box<Faces>>, mono: Option<Box<Faces>>, fallback: Vec<FontFile> },
    Ui(u64, Option<Box<Faces>>),
    Fallback(usize, char, Vec<Option<Face>>, bool),
}

#[derive(Default)]
struct Requests {
    ui: Option<(u64, String)>,
    missing: Option<(usize, char)>,
}

pub(super) struct Worker {
    generation: Arc<AtomicU64>,
    requests: Arc<Mutex<Requests>>,
    signal: mpsc::SyncSender<()>,
    pub ready: mpsc::Receiver<Ready>,
    pub wake: Arc<OnceLock<Wake>>,
}

fn open(file: &FontFile, bold: bool) -> Option<Face> {
    Face::open(fonts::map_file(&file.path)?, file.index, bold, false, None, &[])
}

fn pair(files: &Pair) -> Option<Box<Faces>> {
    Some(Box::new([open(&files[0], false)?, open(&files[1], files[0] == files[1])?]))
}

impl Worker {
    pub fn start() -> Self {
        let (signal, jobs) = mpsc::sync_channel(1);
        let (send, ready) = mpsc::channel();
        let worker = Self { generation: Arc::default(), requests: Arc::default(), signal, ready, wake: Arc::default() };
        let requests = worker.requests.clone();
        let generation = worker.generation.clone();
        let wake = worker.wake.clone();
        let result = std::thread::Builder::new().name("aster-font-faces".into()).spawn(move || {
            let publish = |result| {
                if send.send(result).is_err() { return false; }
                if let Some(wake) = wake.get() { wake(); }
                true
            };
            let shared = fonts::fonts();
            let live = shared.wait();
            let defaults = &live.resolved;
            if !publish(Ready::Defaults {
                ui: defaults.ui.as_ref().and_then(pair),
                mono: defaults.mono.as_ref().and_then(pair),
                fallback: defaults.fallback.clone(),
            }) { return; }
            while jobs.recv().is_ok() {
                let jobs = std::mem::take(&mut *requests.lock().unwrap_or_else(|e| e.into_inner()));
                if let Some((id, name)) = jobs.ui {
                    let files = shared.remembered(&name).or_else(|| live.fc.as_ref()?.family(&name));
                    let faces = files.as_ref().and_then(pair);
                    if generation.load(Ordering::Acquire) == id {
                        if faces.is_some() {
                            if let Some(files) = files { shared.remember(&name, &files); }
                        }
                        if !publish(Ready::Ui(id, faces)) { break; }
                    }
                }
                if let Some((start, c)) = jobs.missing {
                    let files = defaults.fallback.iter().skip(start).map(|file| open(file, false));
                    let (batch, found) = super::fallback::scan(files, |face| face.as_ref().is_some_and(|f| f.covers(c)), || {
                        Arc::strong_count(&requests) == 1 || requests.lock().unwrap_or_else(|e| e.into_inner()).ui.is_some()
                    });
                    if !publish(Ready::Fallback(start, c, batch, found)) { break; }
                }
            }
        });
        if let Err(e) = result { tracing::warn!("font worker: {e}"); }
        worker
    }

    pub fn current(&self, id: u64) -> bool { self.generation.load(Ordering::Acquire) == id }

    pub fn select(&self, name: &str) -> bool {
        let id = self.generation.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        self.requests.lock().unwrap_or_else(|e| e.into_inner()).ui = (!name.is_empty()).then(|| (id, name.to_owned()));
        name.is_empty() || self.notify()
    }

    pub fn missing(&self, start: usize, c: char) -> bool {
        self.requests.lock().unwrap_or_else(|e| e.into_inner()).missing = Some((start, c));
        self.notify()
    }

    fn notify(&self) -> bool {
        !matches!(self.signal.try_send(()), Err(mpsc::TrySendError::Disconnected(())))
    }
}
