use super::*;
use std::sync::{Arc, mpsc::channel};
use std::time::Duration;

#[test]
fn pending_resizes_coalesce_without_waiting_for_the_console() {
    let signal = Arc::new(Signal::default());
    let worker = signal.clone();
    let (sizes, received) = channel();
    let (resume, permit) = channel();
    let thread = std::thread::spawn(move || {
        worker.run(|cols, rows| {
            sizes.send((cols, rows)).unwrap();
            if cols == 80 { permit.recv_timeout(Duration::from_secs(5)).unwrap(); }
            Ok(())
        }).unwrap();
    });
    let next = || received.recv_timeout(Duration::from_secs(5)).unwrap();
    signal.resize(80, 24, false);
    assert_eq!(next(), (80, 24));
    signal.resize(90, 24, true);
    signal.resize(120, 40, false);
    resume.send(()).unwrap();
    assert_eq!(next(), (119, 40));
    assert_eq!(next(), (120, 40));
    signal.stop();
    thread.join().unwrap();
    signal.resize(40, 20, false);
    assert!(signal.next().is_none());
}
