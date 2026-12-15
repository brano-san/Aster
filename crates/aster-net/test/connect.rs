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

#[test]
fn first_worker_failure_allows_next_dial() {
    let queue = OnceLock::new();
    let first = pool(&queue, |_| Err(io::Error::other("cannot start worker")));
    let next = pool(&queue, launch).unwrap();
    let (signal, done) = bounded(1);
    assert!(next.send(Box::new(move || signal.send(()).unwrap())).is_ok());
    done.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(first.err().unwrap().to_string(), "cannot start worker");
}

#[test]
fn address_budget_preserves_the_next_attempt_and_cancellation() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    for close in [false, true] {
        let stop = Cancel::default();
        let budget = std::cell::Cell::new(Duration::from_secs(10));
        let mut calls = Vec::new();
        let addr = listener.local_addr().unwrap();
        let result = try_addresses(&stop, &[addr, addr], || {
            let time = budget.get();
            if time.is_zero() { return Err(ErrorKind::TimedOut.into()); }
            Ok(time)
        }, |target, time| {
            calls.push(time);
            if calls.len() == 1 {
                budget.set(budget.get() - time);
                if close { stop.close(); }
                Err(ErrorKind::TimedOut.into())
            } else {
                TcpStream::connect_timeout(target, time)
            }
        });
        if close {
            assert_eq!(result.unwrap_err().kind(), ErrorKind::Interrupted);
            assert_eq!(calls.len(), 1);
        } else {
            assert!(result.is_ok());
            assert_eq!(calls, [Duration::from_secs(5); 2]);
        }
    }
}

#[test]
fn blocked_dns_cannot_starve_numeric_connections() {
    let (release, locked) = bounded::<()>(0);
    let (started, ready) = bounded(4);
    let mut tasks = Vec::new();
    for _ in 0..4 {
        let signal = Arc::new(Cancel::default());
        let stop = signal.clone();
        let entered = started.clone();
        let wait = locked.clone();
        let thread = thread::spawn(move || {
            dial(stop, Duration::from_secs(10), move || {
                entered.send(()).unwrap();
                let _ = wait.recv();
                Ok(std::iter::empty())
            }, TcpStream::connect_timeout).unwrap_err().kind()
        });
        tasks.push((signal, thread));
    }
    for _ in 0..4 { ready.recv_timeout(Duration::from_secs(5)).unwrap(); }
    for (stop, thread) in tasks {
        stop.close();
        assert_eq!(thread.join().unwrap(), ErrorKind::Interrupted);
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let result = connect("127.0.0.1".into(), listener.local_addr().unwrap().port(), Arc::default(), Duration::from_secs(2));
    drop(release);
    result.unwrap();
}
