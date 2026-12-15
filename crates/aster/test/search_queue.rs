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

#[test]
fn queued_searches_release_replaced_requests_before_a_worker_is_free() {
    enum Job { Pane(usize), Sessions }
    let (begin, started) = bounded(1);
    let (release, stalled) = bounded(1);
    let mut queue = start(move |_, job| {
        if let Job::Pane(0) = job {
            begin.send(()).unwrap();
            let _ = stalled.recv();
        }
    }).unwrap();
    queue.send(1, Job::Pane(0));
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    for i in 1..=100 { queue.send(1, Job::Pane(i)); }
    queue.send(1, Job::Sessions);
    queue.send(1, Job::Pane(101));
    let state = queue.pool.state.lock().unwrap();
    let pending = &state.jobs[&1];
    let count = pending.len();
    drop(state);
    eprintln!("MEASURE queued searches={} payload_bytes={}", count, count * size_of::<Job>());
    assert_eq!(count, 2);
    let state = queue.pool.state.lock().unwrap();
    let pending = &state.jobs[&1];
    assert!(matches!(pending[0], Job::Sessions));
    assert!(matches!(pending[1], Job::Pane(101)));
    drop(state);
    queue.cancel(1);
    assert!(queue.pool.state.lock().unwrap().jobs[&1].is_empty());
    release.send(()).unwrap();
}
