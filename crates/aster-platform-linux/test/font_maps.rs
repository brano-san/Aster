use super::*;
use std::sync::{mpsc, atomic::{AtomicUsize, Ordering}};

#[test]
fn concurrent_font_reads_share_one_reservation() {
    const SIZE: usize = 1024 * 1024;
    let wait = std::time::Duration::from_secs(5);
    let reads = AtomicUsize::new(0);
    let (waiting, arrived) = mpsc::channel();
    let maps = Maps { waiting: Some(waiting), ..Default::default() };
    let path = Path::new("regular");
    let (started, opened) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    struct Font<'a> {
        reads: &'a AtomicUsize,
        started: mpsc::Sender<()>,
        blocked: mpsc::Receiver<()>,
    }
    impl Read for Font<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.started.send(()).unwrap();
            self.blocked.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            buf.fill(42);
            Ok(buf.len())
        }
    }
    std::thread::scope(|scope| {
        let first = scope.spawn(|| maps.load(path, || {
            Some((SIZE, Font { started, blocked, reads: &reads }))
        }).unwrap());
        opened.recv_timeout(wait).unwrap();
        let others: Vec<_> = (0..7).map(|_| scope.spawn(|| maps.load(path, || {
            reads.fetch_add(1, Ordering::SeqCst);
            Some((SIZE, std::io::repeat(0)))
        }).unwrap())).collect();
        let deadline = std::time::Instant::now() + wait;
        let mut threads = std::collections::HashSet::new();
        while threads.len() < 7 {
            threads.insert(arrived.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).unwrap());
        }
        assert_eq!(maps.state.lock().unwrap().reserved, SIZE);
        release.send(()).unwrap();
        let data = first.join().unwrap();
        for other in others { assert!(std::ptr::eq(other.join().unwrap(), data)); }
        assert!(data.len() == SIZE && data[0] == 42);
    });
    let count = reads.load(Ordering::Acquire);
    eprintln!("fonts callers=8 waiting=7 reads={count} payload_bytes={}", count * SIZE);
    assert_eq!(count, 1);
}

#[test]
fn font_budget_rejects_excess_and_overflow() {
    assert!(!fits_font_budget(usize::MAX, 80));
    assert!(!fits_font_budget(0, MAX_FONT + 1));
    assert!(fits_font_budget(MAX_FONTS - 12, 12));
    assert!(!fits_font_budget(MAX_FONTS - 11, 12));
}

#[test]
fn reservations_cover_outstanding_reads_and_failures_allow_retry() {
    let maps = Maps::default();
    let path = Path::new("regular");
    assert!(maps.load(path, || None::<(usize, std::io::Empty)>).is_none());
    assert!(maps.load(path, || Some((100, std::io::empty()))).is_none());
    assert_eq!(maps.state.lock().unwrap().reserved, 0);
    let mut state = maps.state.lock().unwrap();
    assert!(state.loading.is_empty());
    state.reserved = MAX_FONTS - 11;
    drop(state);
    assert!(maps.load(path, || Some((12, std::io::repeat(1)))).is_none());
    maps.state.lock().unwrap().reserved = 0;
    assert_eq!(maps.load(path, || Some((12, std::io::repeat(1)))).unwrap(), &[1; 12]);
    assert_eq!(maps.state.lock().unwrap().reserved, 12);
}
