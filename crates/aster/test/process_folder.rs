use super::*;
use std::sync::mpsc::channel;
use std::time::Duration;

#[test]
fn overlapping_workers_share_the_process_read_but_a_later_read_is_fresh() {
    let reads = Arc::new(Reads::default());
    let first = reads.clone();
    let (entered, busy) = channel();
    let (release, wait) = channel();
    let worker = std::thread::spawn(move || first.read(42, false, |_| {
        entered.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        Some("old".into())
    }));
    busy.recv_timeout(Duration::from_secs(5)).unwrap();
    let other = reads.clone();
    let reader = std::thread::spawn(move || other.read(42, false, |_| panic!()));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while Arc::strong_count(&reads.0.lock().unwrap()[&42]) < 3 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    release.send(()).unwrap();
    assert_eq!(worker.join().unwrap().as_deref(), Some("old"));
    assert_eq!(reader.join().unwrap().as_deref(), Some("old"));
    assert_eq!(reads.read(42, true, |_| Some("new".into())).as_deref(), Some("new"));
}
