use super::*;
use crossbeam_channel::bounded;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

#[test]
fn closing_during_resolution_or_first_address_stops_the_dial() {
    for resolving in [true, false] {
        let signal = Arc::new(Cancel::default());
        let stop = signal.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let attempts = calls.clone();
        let (entered, pending) = bounded(1);
        let (release, locked) = bounded::<()>(0);
        let (result, finished) = bounded(1);
        let (done, ended) = bounded::<()>(0);
        let wait = Duration::from_secs(5);
        let worker = thread::spawn(move || {
            let first = entered.clone();
            let ready = locked.clone();
            let status = dial(stop, wait, move || {
                if resolving {
                    first.send(()).unwrap();
                    let _ = ready.recv();
                }
                Ok([SocketAddr::from(([127, 0, 0, 1], 80)); 4].into_iter())
            }, move |_, remaining| {
                let _keep = &done;
                if attempts.fetch_add(1, Ordering::SeqCst) == 0 && !resolving {
                    entered.send(()).unwrap();
                    let _ = locked.recv();
                }
                assert!(remaining <= wait);
                Err(ErrorKind::ConnectionRefused.into())
            });
            let _ = result.send(status.unwrap_err().kind());
        });
        pending.recv_timeout(wait).unwrap();
        signal.close();
        let status = finished.recv_timeout(Duration::from_secs(2));
        drop(release);
        worker.join().unwrap();
        assert!(matches!(ended.recv_timeout(wait), Err(crossbeam_channel::RecvTimeoutError::Disconnected)));
        assert_eq!(calls.load(Ordering::SeqCst), usize::from(!resolving));
        assert_eq!(status.unwrap(), ErrorKind::Interrupted);
    }
}
