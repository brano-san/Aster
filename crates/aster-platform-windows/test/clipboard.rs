use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

struct Fake {
    attempts: Arc<AtomicUsize>,
    busy: usize,
    gate: mpsc::Receiver<()>,
    content: String,
}

impl Access for Fake {
    type Text = String;
    fn sequence(&self) -> u32 { 1 + self.attempts.load(Ordering::SeqCst) as u32 }
    fn prepare(&self, text: String, html: Option<String>) -> (String, Option<String>) { (text, html) }
    fn open(&mut self) -> bool {
        let n = self.attempts.fetch_add(1, Ordering::SeqCst);
        if n == 0 { self.gate.recv_timeout(Duration::from_secs(3)).unwrap(); }
        n >= self.busy
    }
    fn close(&mut self) {}
    fn read(&mut self, _: bool) -> Option<io::Result<ClipboardData>> { Some(Ok(ClipboardData::Text(self.content.clone()))) }
    fn write(&mut self, text: String, _: Option<String>) -> bool { self.content = text; true }
}

fn fake(busy: usize) -> (Clipboard, mpsc::Sender<()>, Arc<AtomicUsize>) {
    let (release, gate) = mpsc::channel();
    let attempts = Arc::new(AtomicUsize::new(0));
    let clipboard = Clipboard::start(Fake { attempts: attempts.clone(), busy, gate, content: "old".into() }).unwrap();
    (clipboard, release, attempts)
}

fn read(clipboard: &Clipboard, window: u64) -> mpsc::Receiver<(u64, String)> {
    let (tx, rx) = mpsc::channel();
    clipboard.read(false, Box::new(move |data| {
        let ClipboardData::Text(text) = data.unwrap() else { panic!() };
        let _ = tx.send((window, text));
    })).unwrap();
    rx
}

#[test]
fn busy_reads_return_before_the_worker_is_released() {
    let (clipboard, release, attempts) = fake(3);
    let events = read(&clipboard, 7);
    assert!(events.try_recv().is_err());
    release.send(()).unwrap();
    assert_eq!(events.recv_timeout(Duration::from_secs(3)).unwrap(), (7, "old".into()));
    assert_eq!(attempts.load(Ordering::SeqCst), 4);
}

#[test]
fn a_clipboard_held_for_a_while_is_read_once_it_is_released() {
    let (clipboard, release, attempts) = fake(12);
    let events = read(&clipboard, 1);
    release.send(()).unwrap();
    assert_eq!(events.recv_timeout(Duration::from_secs(3)).unwrap(), (1, "old".into()));
    assert_eq!(attempts.load(Ordering::SeqCst), 13);
}

#[test]
fn a_clipboard_held_past_the_limit_reports_busy_instead_of_empty_text() {
    let (clipboard, release, attempts) = fake(usize::MAX);
    let (tx, rx) = mpsc::channel();
    clipboard.read(false, Box::new(move |data| { let _ = tx.send(data.map(|_| ()).map_err(|e| e.kind())); })).unwrap();
    release.send(()).unwrap();
    let started = std::time::Instant::now();
    assert_eq!(rx.recv_timeout(BUSY_LIMIT * 3).unwrap(), Err(io::ErrorKind::ResourceBusy));
    assert!(started.elapsed() < BUSY_LIMIT * 2);
    assert!(attempts.load(Ordering::SeqCst) > 10);
}

#[test]
fn a_closed_receiver_does_not_stop_the_queue() {
    let (clipboard, release, _) = fake(0);
    release.send(()).unwrap();
    drop(read(&clipboard, 2));
    assert_eq!(read(&clipboard, 3).recv_timeout(Duration::from_secs(3)).unwrap(), (3, "old".into()));
}

#[test]
fn immediate_reads_in_another_window_follow_writes() {
    let (clipboard, release, _) = fake(2);
    let second = clipboard.clone();
    clipboard.write("first", Some("<b>first</b>"));
    let first = read(&second, 2);
    second.write("second", None);
    let last = read(&clipboard, 1);
    release.send(()).unwrap();
    assert_eq!(first.recv_timeout(Duration::from_secs(3)).unwrap(), (2, "first".into()));
    assert_eq!(last.recv_timeout(Duration::from_secs(3)).unwrap(), (1, "second".into()));
}

#[test]
fn a_pending_folder_copy_keeps_its_place_before_a_paste() {
    let (clipboard, release, _) = fake(0);
    let (tx, rx) = mpsc::channel();
    clipboard.deferred()(Box::new(move || rx.recv_timeout(Duration::from_secs(3)).ok()));
    let paste = read(&clipboard, 2);
    assert!(paste.try_recv().is_err());
    tx.send("folder".into()).unwrap();
    release.send(()).unwrap();
    assert_eq!(paste.recv_timeout(Duration::from_secs(3)).unwrap(), (2, "folder".into()));
}

struct CountWrites {
    ready: mpsc::Sender<()>,
    gate: mpsc::Receiver<()>,
    started: bool,
    bytes: Arc<AtomicUsize>,
    writes: Arc<AtomicUsize>,
}

impl Access for CountWrites {
    type Text = String;
    fn prepare(&self, text: String, html: Option<String>) -> (String, Option<String>) { (text, html) }
    fn open(&mut self) -> bool {
        if !self.started {
            self.started = true;
            self.ready.send(()).unwrap();
            self.gate.recv().unwrap();
        }
        true
    }
    fn close(&mut self) {}
    fn read(&mut self, _: bool) -> Option<io::Result<ClipboardData>> { Some(Ok(ClipboardData::Text("value".into()))) }
    fn write(&mut self, text: String, _: Option<String>) -> bool {
        self.bytes.fetch_add(text.len(), Ordering::SeqCst);
        self.writes.fetch_add(1, Ordering::SeqCst);
        true
    }
}

#[test]
fn busy_clipboard_bounds_bytes_and_deferred_wait() {
    let (release, gate) = mpsc::channel();
    let (ready, entered) = mpsc::channel();
    let bytes = Arc::new(AtomicUsize::new(0));
    let writes = Arc::new(AtomicUsize::new(0));
    let clipboard = Clipboard::start(CountWrites { ready, gate, started: false, bytes: bytes.clone(), writes: writes.clone() }).unwrap();
    let first = read(&clipboard, 0);
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let block = "x".repeat(4 * 1024 * 1024);
    for _ in 0..32 { clipboard.write(&block, None); }
    {
        let queue = clipboard.queue.lock().unwrap();
        let held: usize = queue.jobs.iter().map(|job| match &job.op {
            Operation::Write(Source::Text(text, html), ..) => text.len() + html.as_ref().map_or(0, String::len),
            _ => 0,
        }).sum();
        println!("blocked jobs={} held_bytes={held} reserved={}", queue.jobs.len(), queue.bytes);
        assert_eq!((queue.jobs.len(), held, queue.bytes), (1, block.len(), block.len()));
    }
    let last = read(&clipboard, 1);
    release.send(()).unwrap();
    first.recv_timeout(Duration::from_secs(5)).unwrap();
    last.recv_timeout(Duration::from_secs(5)).unwrap();
    let (calls, bytes) = (writes.load(Ordering::SeqCst), bytes.load(Ordering::SeqCst));
    println!("publications={calls} published_bytes={bytes}");
    assert_eq!((calls, bytes), (1, block.len()));
}

#[test]
fn failed_copy_does_not_paste_previous_text() {
    let (release, gate) = mpsc::channel();
    let (ready, entered) = mpsc::channel();
    let mut clipboard = Clipboard::start(CountWrites {
        ready, gate, started: false, bytes: Arc::default(), writes: Arc::default(),
    }).unwrap();
    let (notice, error) = mpsc::channel();
    clipboard.failure = Some(Arc::new(move || notice.send(()).unwrap()));
    let before = read(&clipboard, 0);
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    clipboard.write("not published", None);
    clipboard.queue.lock().unwrap().jobs.back_mut().unwrap().deadline = Instant::now();
    let (send, failed) = mpsc::channel();
    clipboard.read(false, Box::new(move |result| send.send(result.err().map(|e| e.kind())).unwrap())).unwrap();
    release.send(()).unwrap();
    assert_eq!(before.recv_timeout(Duration::from_secs(5)).unwrap().1, "value");
    error.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(failed.recv_timeout(Duration::from_secs(5)).unwrap(), Some(io::ErrorKind::ResourceBusy));
    assert_eq!(read(&clipboard, 1).recv_timeout(Duration::from_secs(5)).unwrap().1, "value");
}

#[test]
fn deferred_copy_expires_without_blocking_later_operations() {
    let (clipboard, release, _) = fake(0);
    let (answer, wait) = mpsc::channel();
    let (entered, ready) = mpsc::channel();
    clipboard.deferred()(Box::new(move || {
        entered.send(()).unwrap();
        wait.recv().ok()
    }));
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let (send, failed) = mpsc::channel();
    clipboard.read(false, Box::new(move |result| send.send(result.is_err()).unwrap())).unwrap();
    assert!(failed.recv_timeout(Duration::from_secs(5)).unwrap());
    release.send(()).unwrap();
    assert_eq!(read(&clipboard, 1).recv_timeout(Duration::from_secs(5)).unwrap().1, "old");
    answer.send("late".into()).unwrap();
}

#[test]
fn full_clipboard_rejects_work_before_copying_payload() {
    let (clipboard, release, _) = fake(0);
    let (ready, wait) = mpsc::channel();
    let (resume, gate) = mpsc::channel();
    clipboard.deferred()(Box::new(move || {
        ready.send(()).unwrap();
        gate.recv().ok()
    }));
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(clipboard.publish(MAX_BYTES + 1, || panic!()).is_err());
    for _ in 0..MAX_OPERATIONS {
        clipboard.read(false, Box::new(|_| {})).unwrap();
    }
    assert!(clipboard.read(false, Box::new(|_| {})).is_err());
    assert!(clipboard.publish(1, || panic!()).is_err());
    release.send(()).unwrap();
    resume.send("folder".into()).unwrap();
}

#[test]
fn rejected_copy_cannot_inherit_an_earlier_success() {
    let (release, gate) = mpsc::channel();
    let (ready, entered) = mpsc::channel();
    let clipboard = Clipboard::start(CountWrites { ready, gate, started: false, bytes: Arc::default(), writes: Arc::default() }).unwrap();
    clipboard.write("first", None);
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(clipboard.publish(MAX_BYTES + 1, || panic!()).is_err());
    let (send, failed) = mpsc::channel();
    clipboard.read(false, Box::new(move |result| send.send(result.err().map(|e| e.kind())).unwrap())).unwrap();
    release.send(()).unwrap();
    assert_eq!(failed.recv_timeout(Duration::from_secs(5)).unwrap(), Some(io::ErrorKind::ResourceBusy));
    assert_eq!(read(&clipboard, 1).recv_timeout(Duration::from_secs(5)).unwrap().1, "value");
}

#[test]
fn reads_separate_copies_without_bypassing_the_byte_limit() {
    let (release, gate) = mpsc::channel();
    let (ready, entered) = mpsc::channel();
    let clipboard = Clipboard::start(CountWrites { ready, gate, started: false, bytes: Arc::default(), writes: Arc::default() }).unwrap();
    let first = read(&clipboard, 0);
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let block = "x".repeat(MAX_BYTES / 8);
    for _ in 0..8 {
        clipboard.write(&block, None);
        clipboard.read(false, Box::new(|_| {})).unwrap();
    }
    assert!(clipboard.publish(1, || panic!()).is_err());
    {
        let queue = clipboard.queue.lock().unwrap();
        assert_eq!((queue.jobs.len(), queue.bytes), (16, MAX_BYTES));
    }
    release.send(()).unwrap();
    first.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn read_after_failed_worker() {
    let (mut clipboard, release, attempts) = fake(0);
    release.send(()).unwrap();
    let (tx, rx) = mpsc::channel();
    clipboard.failure = Some(Arc::new(move || tx.send(()).unwrap()));
    clipboard.deferred()(Box::new(|| None));
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let (tx, rx1) = mpsc::channel();
    clipboard.read(false, Box::new(move |data| tx.send(data.is_err()).unwrap())).unwrap();
    assert!(rx1.recv_timeout(Duration::from_secs(3)).unwrap());
    assert_eq!(attempts.load(Ordering::SeqCst), 0);
    assert_eq!(read(&clipboard, 1).recv_timeout(Duration::from_secs(3)).unwrap().1, "old");
    clipboard.deferred()(Box::new(|| None));
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    attempts.fetch_add(1, Ordering::SeqCst);
    assert_eq!(read(&clipboard, 1).recv_timeout(Duration::from_secs(3)).unwrap().1, "old");
    clipboard.deferred()(Box::new(|| None));
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    clipboard.write("new", None);
    assert_eq!(read(&clipboard, 2).recv_timeout(Duration::from_secs(3)).unwrap().1, "new");
}
