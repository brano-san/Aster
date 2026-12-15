use aster_core::folders::DeferredText;
use aster_platform::{ClipboardData, ClipboardFailure, ClipboardReceiver};
use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) const BUSY_LIMIT: Duration = Duration::from_secs(1);
const MAX_OPERATIONS: usize = 32;
pub(crate) const MAX_BYTES: usize = 64 * 1024 * 1024;

pub(crate) trait Access: Send + 'static {
    type Text;
    fn sequence(&self) -> u32 { 0 }
    fn prepare(&self, text: String, html: Option<String>) -> (Self::Text, Option<String>);
    fn open(&mut self) -> bool;
    fn read(&mut self, images: bool) -> Option<io::Result<ClipboardData>>;
    fn write(&mut self, text: Self::Text, html: Option<String>) -> bool;
    fn close(&mut self);
}

enum Source {
    Text(String, Option<String>),
    Deferred(DeferredText),
}

type Receipt = Arc<AtomicBool>;

enum Operation {
    Read(bool, ClipboardReceiver, Option<Receipt>),
    Write(Source, Receipt, Option<ClipboardFailure>),
}

struct Job {
    op: Operation,
    deadline: Instant,
    bytes: usize,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    pending: Option<Receipt>,
    rejected: bool,
    bytes: usize,
}

#[derive(Clone)]
pub(crate) struct Clipboard {
    queue: Arc<Mutex<Queue>>,
    wake: mpsc::SyncSender<()>,
    pub failure: Option<ClipboardFailure>,
}

fn busy() -> io::Error {
    io::Error::new(io::ErrorKind::ResourceBusy, "clipboard busy")
}

impl Clipboard {
    pub fn start(mut access: impl Access) -> io::Result<Self> {
        let (wake, rx) = mpsc::sync_channel(1);
        let queue = Arc::new(Mutex::new(Queue::default()));
        let shared = queue.clone();
        std::thread::Builder::new().name("aster-clipboard".into()).spawn(move || {
            let mut folders = Folders::default();
            let mut failed_at = None;
            while rx.recv().is_ok() {
                loop {
                    let Some(Job { op, deadline, bytes }) = shared.lock().unwrap().jobs.pop_front() else { break };
                    match op {
                        Operation::Read(images, receive, previous) => {
                            let stale = failed_at.take().is_some_and(|seq| seq == 0 || seq == access.sequence());
                            if stale || previous.is_some_and(|ok| !ok.load(Ordering::Acquire)) || !open_until(&mut access, deadline) {
                                receive(Err(busy()));
                            } else {
                                let data = access.read(images);
                                access.close();
                                receive(data.unwrap_or_else(|| Ok(ClipboardData::Text(String::new()))));
                            }
                        }
                        Operation::Write(source, receipt, failure) => {
                            let sequence = access.sequence();
                            let data = match source {
                                Source::Text(text, html) => Some((text, html)),
                                Source::Deferred(read) => folders.resolve(read, deadline).map(|text| (text, None)),
                            };
                            let published = data.is_some_and(|(text, html)| {
                                if text.is_empty() || text.len() > MAX_BYTES || text.contains('\0') { return false; }
                                let (text, html) = access.prepare(text, html);
                                if !open_until(&mut access, deadline) { return false; }
                                let ok = access.write(text, html);
                                access.close();
                                ok
                            });
                            failed_at = (!published).then_some(sequence);
                            receipt.store(published, Ordering::Release);
                            let mut queue = shared.lock().unwrap();
                            queue.bytes -= bytes;
                            if queue.pending.as_ref().is_some_and(|last| Arc::ptr_eq(last, &receipt)) {
                                queue.pending = None;
                            }
                            drop(queue);
                            if !published { failed(failure); }
                        }
                    }
                }
            }
        })?;
        Ok(Self { queue, wake, failure: None })
    }

    fn enqueue(&self, queue: &mut Queue, job: Job) -> io::Result<()> {
        if queue.jobs.len() >= MAX_OPERATIONS { return Err(busy()); }
        if let Err(mpsc::TrySendError::Disconnected(_)) = self.wake.try_send(()) {
            return Err(io::Error::other("clipboard worker stopped"));
        }
        queue.bytes += job.bytes;
        queue.jobs.push_back(job);
        Ok(())
    }

    pub fn read(&self, images: bool, receive: ClipboardReceiver) -> io::Result<()> {
        let deadline = Instant::now() + BUSY_LIMIT;
        let mut queue = self.queue.lock().unwrap();
        let previous = if queue.rejected { Some(Arc::default()) } else { queue.pending.clone() };
        let op = Operation::Read(images, receive, previous);
        self.enqueue(&mut queue, Job { op, deadline, bytes: 0 })?;
        queue.rejected = false;
        Ok(())
    }

    fn publish(&self, bytes: usize, source: impl FnOnce() -> Source) -> io::Result<()> {
        let deadline = Instant::now() + BUSY_LIMIT;
        let mut queue = self.queue.lock().unwrap();
        queue.rejected = true;
        let replaced = queue.jobs.back().filter(|job| matches!(job.op, Operation::Write(..))).map(|job| job.bytes);
        let retained = queue.bytes - replaced.unwrap_or(0);
        if bytes > MAX_BYTES - retained || (replaced.is_none() && queue.jobs.len() >= MAX_OPERATIONS) {
            return Err(busy());
        }
        if replaced.is_some() {
            queue.jobs.pop_back();
            queue.bytes = retained;
        }
        let receipt = Arc::new(AtomicBool::new(false));
        let op = Operation::Write(source(), receipt.clone(), self.failure.clone());
        self.enqueue(&mut queue, Job { op, deadline, bytes })?;
        queue.pending = Some(receipt);
        queue.rejected = false;
        Ok(())
    }

    pub fn deferred(&self) -> aster_core::folders::ClipboardQueue {
        let clipboard = self.clone();
        Arc::new(move |read| {
            if clipboard.publish(0, || Source::Deferred(read)).is_err() { failed(clipboard.failure.clone()); }
        })
    }

    pub fn write(&self, text: &str, html: Option<&str>) {
        let bytes = text.len().saturating_add(html.map_or(0, str::len));
        if !text.is_empty() && self.publish(bytes, || Source::Text(text.to_owned(), html.map(str::to_owned))).is_err() {
            failed(self.failure.clone());
        }
    }
}

fn failed(failure: Option<ClipboardFailure>) {
    if let Some(report) = failure { report(); } else { tracing::warn!("clipboard write failed"); }
}

type Lookup = (DeferredText, mpsc::Sender<Option<String>>);

#[derive(Default)]
struct Folders(Option<mpsc::SyncSender<Lookup>>);

impl Folders {
    fn resolve(&mut self, read: DeferredText, deadline: Instant) -> Option<String> {
        if Instant::now() >= deadline { return None; }
        if self.0.is_none() {
            let (tx, rx) = mpsc::sync_channel::<Lookup>(1);
            std::thread::Builder::new().name("aster-copy-folder".into()).spawn(move || {
                for (read, reply) in rx { let _ = reply.send(read()); }
            }).ok()?;
            self.0 = Some(tx);
        }
        let (reply, result) = mpsc::channel();
        self.0.as_ref()?.try_send((read, reply)).ok()?;
        result.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok().flatten()
    }
}

fn open_until(access: &mut impl Access, deadline: Instant) -> bool {
    let mut pause = Duration::from_millis(5);
    while Instant::now() < deadline {
        if access.open() { return true; }
        std::thread::sleep(pause.min(deadline.saturating_duration_since(Instant::now())));
        pause = (pause * 2).min(Duration::from_millis(50));
    }
    false
}

#[cfg(test)]
#[path = "../test/clipboard.rs"]
mod tests;
