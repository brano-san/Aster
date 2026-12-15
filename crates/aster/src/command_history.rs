use aster_core::command_history::Entry;
use aster_platform::WindowId;
use crossbeam_channel::{unbounded, Receiver, Sender};
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
use std::time::{Duration, Instant, SystemTime};

const CAP: usize = 10_000;
const PRUNE: usize = 1000;

pub enum Job {
    Append(WindowId, Entry),
    Read(WindowId, u64),
}

pub enum Reply {
    Error(WindowId, String),
    Loaded(WindowId, Answer),
}

const PENDING_JOBS: usize = 4096;
const PENDING_BYTES: usize = 2 * 1024 * 1024;
const BATCH: usize = 64;
const LOCK_WAIT: Duration = Duration::from_millis(500);

#[derive(Default)]
struct Budget {
    bytes: AtomicUsize,
    jobs: AtomicUsize,
}

fn reserve(counter: &AtomicUsize, add: usize, limit: usize) -> bool {
    let mut current = counter.load(Ordering::Relaxed);
    while let Some(next) = current.checked_add(add).filter(|n| *n <= limit) {
        match counter.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return true,
            Err(actual) => current = actual,
        }
    }
    false
}

type HistoryResult = (u64, Result<Vec<Entry>, String>);
type Snapshot = Result<Arc<Vec<Entry>>, String>;

#[derive(Default)]
struct ReadState {
    queued: Option<(u64, usize)>,
    latest: u64,
    result: Option<(u64, Snapshot)>,
    closed: bool,
}

#[derive(Clone, Default)]
pub struct Answer(Arc<std::sync::Mutex<ReadState>>);

impl Answer {
    pub fn take(self) -> Option<HistoryResult> {
        let mut state = self.0.lock().unwrap();
        let (request, result) = state.result.take()?;
        if state.closed || request != state.latest { return None; }
        drop(state);
        Some((request, result.map(Arc::unwrap_or_clone)))
    }

    fn begin(&self, ticket: u64) -> Option<u64> {
        let mut state = self.0.lock().unwrap();
        if state.closed || state.queued?.0 != ticket { return None; }
        state.queued = None;
        Some(state.latest)
    }

    fn publish(&self, request: u64, result: Snapshot) -> bool {
        let mut state = self.0.lock().unwrap();
        if state.closed || request != state.latest { return false; }
        state.result.replace((request, result)).is_none()
    }
}

pub struct Queue {
    reads: std::sync::Mutex<std::collections::HashMap<WindowId, Answer>>,
    revision: AtomicUsize,
    tx: Sender<Request>,
    budget: Arc<Budget>,
}

struct Request {
    job: Job,
    read: Option<Answer>,
    deadline: Instant,
    reserved: usize,
    budget: Arc<Budget>,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.budget.bytes.fetch_sub(self.reserved, Ordering::Relaxed);
        self.budget.jobs.fetch_sub(1, Ordering::Relaxed);
    }
}

fn queue() -> (Queue, Receiver<Request>) {
    let (tx, rx) = unbounded();
    (Queue { tx, reads: Default::default(), revision: AtomicUsize::default(), budget: Arc::default() }, rx)
}

impl Queue {
    pub fn close(&self, window: WindowId) {
        if let Some(answer) = self.reads.lock().unwrap().remove(&window) {
            let mut state = answer.0.lock().unwrap();
            state.closed = true;
            state.result = None;
        }
    }

    pub fn send(&self, job: Job) -> io::Result<()> {
        if let Job::Read(window, request) = job {
            let generation = self.revision.load(Ordering::Relaxed);
            let answer = self.reads.lock().unwrap().entry(window).or_default().clone();
            let mut state = answer.0.lock().unwrap();
            if state.queued.is_some_and(|(_, version)| version == generation) {
                state.latest = request;
                return Ok(());
            }
            self.push(job, Some(answer.clone()))?;
            state.latest = request;
            state.queued = Some((request, generation));
            return Ok(());
        }
        self.push(job, None)?;
        self.revision.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn push(&self, job: Job, read: Option<Answer>) -> io::Result<()> {
        let reserved = match &job {
            Job::Append(_, entry) => entry.command.text.capacity() + entry.profile.capacity()
                + entry.host.as_ref().map_or(0, String::capacity) + entry.command.timing.cwd.as_ref().map_or(0, String::capacity),
            Job::Read(..) => 0,
        };
        let full = || io::Error::other("command history queue full");
        if !reserve(&self.budget.jobs, 1, PENDING_JOBS) { return Err(full()); }
        if !reserve(&self.budget.bytes, reserved, PENDING_BYTES) {
            self.budget.jobs.fetch_sub(1, Ordering::Relaxed);
            return Err(full());
        }
        let request = Request { job, read, deadline: Instant::now() + LOCK_WAIT, reserved, budget: self.budget.clone() };
        self.tx.send(request).map_err(|_| io::Error::other("worker disconnected"))
    }
}

pub fn start(path: Option<PathBuf>, reply: impl Fn(Reply) + Send + 'static) -> io::Result<(Queue, std::thread::JoinHandle<()>)> {
    let (tx, rx) = queue();
    let worker = std::thread::Builder::new().name("aster-command-history".into()).spawn(move || run(path, rx, reply))?;
    Ok((tx, worker))
}

fn run(path: Option<PathBuf>, rx: Receiver<Request>, reply: impl Fn(Reply)) {
    let mut store = path.map(|path| Store { path, stamp: None, reported_bad: 0 });
    let mut pending = None;
    let mut batch = Vec::new();
    while let Some(first) = pending.take().or_else(|| rx.recv().ok()) {
        let store = store.as_mut().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "data directory unavailable"));
        let deadline = first.deadline;
        if matches!(first.job, Job::Read(..)) {
            let mut requests = Vec::new();
            for read in std::iter::once(first).chain(rx.try_iter().take(rx.len().min(BATCH - 1))) {
                let Job::Read(window, ticket) = read.job else { pending = Some(read); break };
                let answer = read.read.as_ref().expect("history read");
                if let Some(id) = answer.begin(ticket) { requests.push((window, id, answer.clone())); }
            }
            if requests.is_empty() { continue; }
            let result = store.and_then(|s| s.read(deadline)).map(Arc::new).map_err(|e| e.to_string());
            for (window, request, answer) in requests {
                if answer.publish(request, result.clone()) { reply(Reply::Loaded(window, answer)); }
            }
            continue;
        }
        let mut bytes = first.reserved;
        batch.push(first);
        while batch.len() < BATCH {
            let Ok(next) = rx.try_recv() else { break };
            if matches!(next.job, Job::Read(..)) || bytes + next.reserved > 256 * 1024 {
                pending = Some(next);
                break;
            }
            bytes += next.reserved;
            batch.push(next);
        }
        let entries: Vec<_> = batch.iter().filter_map(|r| match &r.job {
            Job::Append(_, entry) => Some(entry),
            Job::Read(..) => None,
        }).collect();
        if let Err(error) = store.and_then(|s| s.append(&entries, deadline)) {
            let mut reported = std::collections::HashSet::new();
            for request in &batch {
                if let Job::Append(window, _) = request.job {
                    if reported.insert(window) { reply(Reply::Error(window, error.to_string())); }
                }
            }
        }
        batch.clear();
    }
}

struct Records {
    rows: VecDeque<Entry>,
    bad: usize,
    valid: u64,
    newline: bool,
}

impl Records {
    fn load(file: &File) -> io::Result<Self> {
        let mut rows = VecDeque::new();
        let mut valid = 0;
        let mut bad = 0;
        let mut newline = true;
        let mut reader = BufReader::new(file);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            if reader.read_until(b'\n', &mut bytes)? == 0 { break; }
            let terminated = bytes.ends_with(b"\n");
            let entry = match serde_json::from_slice(&bytes) {
                Ok(entry) => entry,
                Err(_) if !terminated => break,
                Err(_) => { bad += 1; valid += bytes.len() as u64; newline = true; continue; }
            };
            if rows.len() == CAP { rows.pop_front(); }
            rows.push_back(entry);
            valid += bytes.len() as u64;
            newline = terminated;
        }
        Ok(Self { rows, bad, valid, newline })
    }
}

struct Store {
    path: PathBuf,
    reported_bad: usize,
    stamp: Option<(u64, SystemTime, usize)>,
}

impl Store {
    fn lock(&self, deadline: Instant) -> io::Result<File> {
        #[cfg(windows)]
        use aster_platform_windows::config_lock::try_lock;
        #[cfg(target_os = "linux")]
        use aster_platform_linux::config_lock::try_lock;
        if let Some(dir) = self.path.parent() { std::fs::create_dir_all(dir)?; }
        let path = self.path.with_extension("jsonl.lock");
        loop {
            if let Some(file) = try_lock(&path)? { return Ok(file); }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() { return Err(io::ErrorKind::TimedOut.into()); }
            std::thread::sleep(left.min(Duration::from_millis(10)));
        }
    }

    fn records(&mut self, file: &File) -> io::Result<Records> {
        let records = Records::load(file)?;
        if records.bad != 0 && records.bad != self.reported_bad { tracing::warn!(count = records.bad, "skipping invalid command history records"); }
        self.reported_bad = records.bad;
        Ok(records)
    }

    fn read(&mut self, deadline: Instant) -> io::Result<Vec<Entry>> {
        let _lock = self.lock(deadline)?;
        match File::open(&self.path) {
            Ok(file) => Ok(self.records(&file)?.rows.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    fn append(&mut self, entries: &[&Entry], deadline: Instant) -> io::Result<()> {
        let _lock = self.lock(deadline)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).truncate(false).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&self.path)?;
        let meta = file.metadata()?;
        let mut count = self.stamp.take().filter(|(len, modified, _)| *len == meta.len() && Some(*modified) == meta.modified().ok()).map(|(_, _, n)| n);
        if count.is_none_or(|n| n + entries.len() > CAP) {
            let mut records = self.records(&file)?;
            count = Some(records.rows.len());
            if records.rows.len() + entries.len() > CAP {
                records.rows.drain(..PRUNE);
                records.rows.extend(entries.iter().copied().cloned());
                let mut text = String::new();
                for entry in &records.rows {
                    text.push_str(&serde_json::to_string(entry)?);
                    text.push('\n');
                }
                drop(file);
                crate::config_file::write_text(&self.path, &text, None)?;
                self.reported_bad = 0;
                let meta = self.path.metadata()?;
                self.stamp = meta.modified().ok().map(|time| (meta.len(), time, records.rows.len()));
                return Ok(());
            }
            if records.valid < meta.len() { file.set_len(records.valid)?; }
            file.seek(SeekFrom::End(0))?;
            if !records.newline { file.write_all(b"\n")?; }
        }
        let offset = file.seek(SeekFrom::End(0))?;
        let mut line = Vec::new();
        for entry in entries {
            serde_json::to_writer(&mut line, entry)?;
            line.push(b'\n');
        }
        #[cfg(test)]
        tests::SYNCS.with(|n| n.set(n.get() + 1));
        if let Err(error) = file.write_all(&line).and_then(|_| file.sync_data()) {
            file.set_len(offset)?;
            return Err(error);
        }
        let meta = file.metadata()?;
        self.stamp = meta.modified().ok().map(|time| (meta.len(), time, count.unwrap_or(0) + entries.len()));
        Ok(())
    }
}

#[cfg(test)]
#[path = "../test/command_history.rs"]
mod tests;
