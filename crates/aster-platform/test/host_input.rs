use super::*;
use std::time::Duration;

#[test]
fn host_input_waits_for_credit_or_revoke() {
    let (sender, receiver) = channel(16);
    let mut bytes = 0usize;
    for _ in 0..16 {
        let Ok(credit) = sender.reserve(crate::host::MAX_FRAME, Instant::now(), || false) else { break };
        let data = Vec::<u8>::with_capacity(crate::host::MAX_FRAME);
        bytes += data.capacity() * std::mem::size_of::<u8>();
        sender.send(data, credit).unwrap();
    }
    WAITS.set(0);
    let deadline = Instant::now() + Duration::from_millis(100);
    assert!(matches!(sender.reserve(1, deadline, || false), Err(e) if e.kind() == io::ErrorKind::TimedOut));
    let waits = WAITS.get();
    eprintln!("input_reserved_bytes={bytes} waits_per_timeout={waits}");
    assert!(waits <= 1);
    assert_eq!(bytes, crate::host::MAX_FRAME);
    let (ready, waiting) = mpsc::channel();
    *sender.capacity.waiting.lock().unwrap() = Some(ready);
    let interrupt = sender.interrupt();
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let blocked = s.spawn(|| sender.reserve(1, Instant::now() + Duration::from_secs(10), || cancelled.load(std::sync::atomic::Ordering::Acquire)));
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        cancelled.store(true, std::sync::atomic::Ordering::Release);
        interrupt();
        assert!(matches!(blocked.join().unwrap(), Err(e) if e.kind() == io::ErrorKind::BrokenPipe));
    });
    drop(receiver.messages.recv().unwrap());
    assert!(sender.reserve(1, Instant::now(), || false).is_ok());
    drop(receiver);
    assert!(matches!(sender.reserve(1, Instant::now(), || false), Err(e) if e.kind() == io::ErrorKind::BrokenPipe));
}
