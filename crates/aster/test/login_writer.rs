use super::*;

#[test]
fn full_reply_queue_reports_once_and_stops_the_script() {
    let (queue, incoming) = bounded(SLOTS);
    let mut replies = Replies(Some(queue));
    let mut failures = 0;
    for i in 0..SLOTS + 2 { replies.send(vec![i as u8], false, || failures += 1); }
    assert_eq!(failures, 1);
    assert_eq!(incoming.try_iter().map(|r| r.bytes[0]).collect::<Vec<_>>(), (0..SLOTS as u8).collect::<Vec<_>>());
    assert!(!replies.available());
}

thread_local! {
    pub static CHANNELS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub static GROWTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn login_inputs_reuse_acknowledgements_and_small_buffers() {
    CHANNELS.set(0);
    GROWTH.set(0);
    let mut keys: Line = Arc::new(Mutex::new(Box::new(io::sink())));
    let mut raw = keys.clone();
    let login = Arc::<aster_platform::LoginGate>::default();
    let mut replies = connect(&mut keys, &mut raw, None, login.clone(), || panic!());
    replies.send(vec![13], true, || panic!());
    for i in 0..10_000 {
        let line = if i % 2 == 0 { &keys } else { &raw };
        line.lock().unwrap().write_all(b"12345678").unwrap();
    }
    assert!(login.ready());
    eprintln!("writes=10000 channels={} grown_bytes={}", CHANNELS.get(), GROWTH.get());
    assert_eq!(CHANNELS.get(), 2);
    assert_eq!(GROWTH.get(), 16);
    keys.lock().unwrap().write_all(&vec![1; 128 * 1024]).unwrap();
    GROWTH.set(0);
    keys.lock().unwrap().write_all(b"12345678").unwrap();
    assert_eq!(GROWTH.get(), 8);
}

#[test]
fn login_worker_failure_releases_both_inputs() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> { Err(io::ErrorKind::BrokenPipe.into()) }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }
    let mut keys: Line = Arc::new(Mutex::new(Box::new(Broken)));
    let mut raw = keys.clone();
    let _replies = connect(&mut keys, &mut raw, None, Arc::default(), || panic!());
    assert!(keys.lock().unwrap().write_all(b"x").is_err());
    assert!(raw.lock().unwrap().write_all(b"y").is_err());
}
