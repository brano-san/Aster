use super::*;
use crossbeam_channel::bounded;
use std::time::Duration;

#[test]
fn archive_reveal_coalesces_and_stops_obsolete_decoders() {
    let mut worker = Worker::default();
    let snapshot = Arc::new(Snapshot::default());
    let (release, queued) = bounded(1);
    let (start, started) = bounded(1);
    let (send, results) = bounded(20);
    for line in 0..20 {
        let reply = send.clone();
        let start = start.clone();
        let queued = queued.clone();
        worker.submit(snapshot.clone(), line, move |result| {
            assert_eq!(result.unwrap(), "");
            if line == 0 {
                start.send(()).unwrap();
                queued.recv().unwrap();
            }
            reply.send((line, std::thread::current().id())).unwrap();
        });
        if line == 0 { started.recv_timeout(Duration::from_secs(5)).unwrap(); }
    }
    drop(send);
    release.send(()).unwrap();
    let mut replies: Vec<_> = results.iter().collect();
    replies.sort_by_key(|r| r.0);
    let threads: std::collections::HashSet<_> = replies.iter().map(|r| r.1).collect();
    eprintln!("archive requests=20 reads={} workers={}", replies.len(), threads.len());
    assert_eq!(replies.len(), 2);
    assert_eq!(threads.len(), 1);
    assert_eq!(replies[0].0, 0);
    assert_eq!(replies.last().unwrap().0, 19);
}

#[test]
fn closing_search_skips_waiting_snapshot() {
    let mut worker = Worker::default();
    let snapshot = Arc::new(Snapshot::default());
    let (release, queued) = bounded(1);
    let (start, started) = bounded(1);
    worker.submit(snapshot.clone(), 0, move |_| {
        start.send(()).unwrap();
        queued.recv().unwrap();
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let (received, replies) = bounded(1);
    let obsolete = Arc::new(Snapshot::default());
    worker.submit(obsolete.clone(), 1, move |_| received.send(()).unwrap());
    drop(obsolete);
    release.send(()).unwrap();
    assert_eq!(replies.recv_timeout(Duration::from_secs(5)), Err(crossbeam_channel::RecvTimeoutError::Disconnected));
}
