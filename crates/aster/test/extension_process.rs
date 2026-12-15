use super::*;
use aster_ext::{Permission, Permissions};

#[test]
fn rpc_write_and_clipboard_require_their_own_permission() {
    let text = json!({"text":"example"});
    let perms: Permissions = [Permission::PaneWrite].into_iter().collect();
    assert!(matches!(action(&perms, "pane/write", Some(&text)), Ok(Action::Write(_))));
    assert_eq!(action(&perms, "clipboard/set", Some(&text)).unwrap_err().code, -32003);
    let perms = [Permission::ClipboardSet].into_iter().collect();
    assert!(matches!(action(&perms, "clipboard/set", Some(&text)), Ok(Action::Clipboard(_))));
    assert_eq!(action(&perms, "pane/write", Some(&text)).unwrap_err().code, -32003);
    assert!(matches!(action(&Permissions::new(), "notify", Some(&text)), Ok(Action::Notify(_))));
}

#[test]
fn command_reserve_keeps_fifo_order_and_reports_full_and_disconnected() {
    let (input, queue) = bounded(CAPACITY);
    let mut process = Process { input: Some(input), thread: thread::spawn(|| {}) };
    for _ in 0..CAPACITY - COMMAND_RESERVE { assert!(process.output(1, "output", 0)); }
    assert!(!process.output(1, "overflow", 0));
    for _ in 0..COMMAND_RESERVE { process.send("run", "title", None).unwrap(); }
    assert_eq!(process.send("extra", "title", None), Err(CommandError::Busy));
    for _ in 0..CAPACITY - COMMAND_RESERVE { assert!(queue.try_recv().unwrap().contains("pane/output")); }
    for _ in 0..COMMAND_RESERVE { assert!(queue.try_recv().unwrap().contains("command/run")); }
    assert!(queue.is_empty());
    drop(queue);
    assert_eq!(process.send("run", "", None), Err(CommandError::Stopped));
    process.stop();
    assert_eq!(process.send("run", "", None), Err(CommandError::Stopped));
    process.thread.join().unwrap();
}

#[test]
fn extension_stop_releases_inherited_pipe_readers() {
    let (reading, wait) = bounded(2);
    let (joined, finished) = bounded(1);
    let mut inherited = Vec::new();
    let mut workers = Vec::new();
    for _ in 0..2 {
        let (reader, mut writer) = std::io::pipe().unwrap();
        inherited.push(writer.try_clone().unwrap());
        writer.write_all(b"last line\n").unwrap();
        drop(writer);
        let ready = reading.clone();
        workers.push(crate::Native::child_pipe(reader).unwrap().spawn(move |stream| {
            let mut reader = BufReader::new(stream);
            assert_eq!(read_line(&mut reader).unwrap().unwrap(), b"last line\n");
            ready.send(()).unwrap();
            let _ = read_line(&mut reader);
        }).unwrap());
    }
    for _ in 0..2 { wait.recv_timeout(Duration::from_secs(5)).unwrap(); }
    let cleanup = thread::spawn(move || {
        drop(workers);
        joined.send(()).unwrap();
    });
    finished.recv_timeout(Duration::from_secs(5)).unwrap();
    cleanup.join().unwrap();
    for mut inherited in inherited { assert!(inherited.write_all(b"closed").is_err()); }
}

#[test]
fn extension_updates_bound_backlog_and_yield_a_frame() {
    let source = crate::extension_actions::Source::default();
    let (events, waiting) = crossbeam_channel::unbounded();
    let params = json!({"text": "n".repeat(16_384)});
    for _ in 0..10_000 {
        let notification = action(&Permissions::new(), "notify", Some(&params)).unwrap();
        source.push(notification, true, |source| events.send(Update::Actions(source)).unwrap()).unwrap();
    }
    let pending = waiting.len();
    let mut actions = crate::extension_actions::Pending::default();
    for event in waiting.try_iter() {
        let Update::Actions(source) = event else { panic!() };
        actions.push("extension".into(), source);
    }
    let mut bytes = 0;
    assert!(!actions.drain(|_, action| {
        let Action::Notify(text) = action else { panic!() };
        bytes += text.capacity() * size_of::<u8>();
    }));
    eprintln!("notifications backlog={pending} payload_bytes={bytes}");
    assert_eq!(pending, 1);
    assert_eq!(bytes, 16_384);
}

#[test]
fn initialized_protocol_uses_a_slow_fallback_and_honors_request_deadlines() {
    let now = Instant::now();
    let interval = protocol_wait(None, now);
    assert_eq!(interval, Duration::from_secs(1));
    assert_eq!(protocol_wait(Some(now + POLL), now), POLL);
    assert!(protocol_wait(Some(now), now).is_zero());
    eprintln!("idle process checks_per_120s={}", 120000 / interval.as_millis());
}

#[test]
fn pane_output_matches_the_rpc_encoder_including_escapes_and_utf8_limit() {
    let boundary = "🙂".repeat(16_384);
    for text in ["", "a\r\n\"\\\u{0}界", &boundary, "\t[redacted]\n"] {
        let pane = u64::MAX;
        let dropped = u64::MAX;
        let line = output_line(pane, text, dropped).unwrap();
        assert_eq!(line, notification("pane/output", Some(json!({ "pane":pane, "text":text, "dropped":dropped }))));
        assert_eq!(line.lines().count(), 1);
        assert!(line.ends_with('\n'));
        if text == boundary { assert_eq!(line.capacity(), text.len() + 128); }
    }
}
