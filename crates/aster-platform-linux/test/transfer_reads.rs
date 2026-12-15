use super::*;

struct Counted {
    list: std::io::Cursor<Vec<u8>>,
    origin: std::thread::ThreadId,
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl std::io::Read for Counted {
    fn read(&mut self, data: &mut [u8]) -> std::io::Result<usize> {
        if self.origin == std::thread::current().id() { self.calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
        self.list.read(data)
    }
}

#[test]
fn file_drop_reader_never_reads_on_the_event_thread() {
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let input = Counted {
        list: std::io::Cursor::new("file:///dir/a%20b\n".repeat(MAX_DROP_FILES).into_bytes()),
        origin: std::thread::current().id(),
        calls: calls.clone(),
    };
    let (wake, wait) = std::sync::mpsc::channel();
    let mut reads = Reads::default();
    let ticket = reads.submit(move || drop_paths(input), move || wake.send(()).unwrap()).unwrap();
    wait.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    let (actual, paths) = reads.completed().unwrap();
    assert_eq!(ticket, actual);
    assert!(reads.completed().is_none());
    assert_eq!(paths.len(), MAX_DROP_FILES);
    let count = calls.load(std::sync::atomic::Ordering::Relaxed);
    eprintln!("drag paths={} ui_reads={count}", paths.len());
    assert_eq!(count, 0);
}

#[test]
fn stalled_reads_release_capacity_only_on_completion() {
    let mut reads = Reads::default();
    let (wake, wait) = std::sync::mpsc::channel();
    let mut pending = Vec::new();
    for index in 0..MAX_READS {
        let (release, stalled) = std::sync::mpsc::channel();
        let wake = wake.clone();
        let ticket = reads.submit(move || { let _ = stalled.recv(); index }, move || wake.send(()).unwrap()).unwrap();
        pending.push((ticket, release));
    }
    assert!(reads.completed().is_none());
    assert_eq!(reads.submit(|| 0, || {}).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    for (index, (ticket, release)) in pending.into_iter().enumerate().rev() {
        release.send(()).unwrap();
        wait.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(reads.completed(), Some((ticket, index)));
    }
    assert!(reads.submit(|| 0, || {}).is_ok());
}
