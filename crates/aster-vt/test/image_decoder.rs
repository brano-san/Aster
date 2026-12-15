use super::*;

#[test]
fn timed_out_decode_keeps_its_slot_and_only_two_jobs_wait() {
    let decoder = Decoder::default();
    let (release, gate) = mpsc::channel();
    let (seen, flags) = mpsc::channel();
    let (started, ready) = mpsc::channel();
    let running = decoder.submit(move |cancel| {
        started.send(()).unwrap();
        gate.recv().unwrap();
        seen.send(cancel.load(Ordering::Acquire)).unwrap();
    });
    ready.recv_timeout(Duration::from_secs(2)).unwrap();
    let expired = decoder.submit(|_| 1);
    let next = decoder.submit(|_| 2);
    let last = decoder.submit(|_| 3);
    assert!(expired.wait(Duration::ZERO).is_none());
    assert!(running.wait(Duration::ZERO).is_none());
    release.send(()).unwrap();
    assert!(flags.recv_timeout(Duration::from_secs(2)).unwrap());
    assert_eq!(next.wait(Duration::from_secs(2)), Some(2));
    assert_eq!(last.wait(Duration::from_secs(2)), Some(3));
}

#[test]
fn a_panicking_decode_releases_the_worker_for_queued_and_later_images() {
    let decoder = Decoder::default();
    let (release, gate) = mpsc::channel();
    let failing = decoder.submit(move |_| {
        gate.recv().unwrap();
        panic!("test decode failed");
    });
    let queued = decoder.submit(|_| 7);
    release.send(()).unwrap();
    let timeout = Duration::from_secs(2);
    assert_eq!(failing.wait(timeout), None::<()>);
    assert_eq!(queued.wait(timeout), Some(7));
    assert_eq!(decoder.submit(|_| 8).wait(timeout), Some(8));
}

#[test]
fn sequential_decodes_share_one_worker_until_confirmed_expiry() {
    let decoder = Decoder::default();
    let (events,recv) = mpsc::channel();
    decoder.0.0.lock().unwrap().idle = Some(events);
    let timeout = Duration::from_secs(5);
    let (completed,jobs) = mpsc::channel();
    let submit = |i| {
        let sent = completed.clone();
        let result = decoder.submit(move |_| {
            sent.send(i).unwrap();
            std::thread::current().id()
        }).wait(timeout).unwrap();
        assert!(recv.recv_timeout(timeout).unwrap());
        result
    };
    let expire = || {
        let (lock,ready) = &*decoder.0;
        lock.lock().unwrap().expire = true;
        ready.notify_one();
        assert!(!recv.recv_timeout(timeout).unwrap());
        let mut state = lock.lock().unwrap();
        assert!(!state.running);
        state.expire = false;
    };
    let first = submit(0);
    for i in 1..128 { assert_eq!(submit(i),first); }
    expire();
    assert_ne!(submit(128),first);
    expire();
    assert_eq!(jobs.try_iter().collect::<Vec<_>>(),(0..129).collect::<Vec<_>>());
}
