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
