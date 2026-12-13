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
    fn open(&mut self) -> bool {
        let n = self.attempts.fetch_add(1, Ordering::SeqCst);
        if n == 0 { self.gate.recv_timeout(Duration::from_secs(3)).unwrap(); }
        n >= self.busy
    }
    fn close(&mut self) {}
    fn read(&mut self, _: bool) -> Option<io::Result<ClipboardData>> { Some(Ok(ClipboardData::Text(self.content.clone()))) }
    fn write(&mut self, text: String, _: Option<String>) { self.content = text; }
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
