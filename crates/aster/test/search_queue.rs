use super::*;
use crossbeam_channel::bounded;
use std::time::Duration;

#[test]
fn second_window_search_finishes_during_blocked_archive_read() {
    let (started, wait) = bounded(1);
    let (release, stalled) = bounded(1);
    let (done, results) = bounded(4);
    let mut queue = start(move |window, request| {
        if (window, request) == (1, 0) {
            started.send(()).unwrap();
            let _ = stalled.recv();
        }
        done.send((window, request)).unwrap();
    }).unwrap();
    let timeout = Duration::from_secs(5);
    queue.send(1, 0);
    wait.recv_timeout(timeout).unwrap();
    queue.send(1, 1);
    queue.send(2, 0);
    let first = results.recv_timeout(timeout).unwrap();
    eprintln!("search other_window_waiting={}", usize::from(first != (2, 0)));
    assert_eq!(first, (2, 0));
    assert!(results.is_empty());
    drop(queue);
    release.send(()).unwrap();
    assert_eq!(results.recv_timeout(timeout).unwrap(), (1, 0));
    assert_eq!(results.recv_timeout(timeout).unwrap(), (1, 1));
    assert_eq!(results.recv_timeout(timeout), Err(crossbeam_channel::RecvTimeoutError::Disconnected));
}
