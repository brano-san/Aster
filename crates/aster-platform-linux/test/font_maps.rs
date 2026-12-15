use super::*;
use std::sync::{Barrier, atomic::{AtomicUsize, Ordering}};

struct Font<'a> {
    reads: &'a AtomicUsize,
    barrier: &'a Barrier,
}

impl Read for Font<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.barrier.wait();
        buf.fill(42);
        Ok(buf.len())
    }
}

#[test]
fn concurrent_font_reads_share_one_reservation() {
    const SIZE: usize = 1024 * 1024;
    let reads = AtomicUsize::new(0);
    let barrier = Barrier::new(1);
    let start = Barrier::new(8);
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8).map(|_| scope.spawn(|| {
            start.wait();
            load(Path::new("regular"), || Some((SIZE, Font { reads: &reads, barrier: &barrier }))).unwrap()
        })).collect();
        let data: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(data.iter().all(|d| d.len() == SIZE && d[0] == 42 && std::ptr::eq(*d, data[0])));
    });
    let count = reads.load(Ordering::Acquire);
    eprintln!("fonts callers=8 reads={count} payload_bytes={}", count * SIZE);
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
