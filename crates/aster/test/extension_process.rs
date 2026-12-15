use super::*;
use aster_ext::{Permission, Permissions};

#[test]
fn rpc_write_and_clipboard_require_their_own_permission() {
    let text = json!({"text":"example"});
    let perms: Permissions = [Permission::PaneWrite].into_iter().collect();
    assert!(matches!(action(&perms, "pane/write", Some(text.clone())), Ok(Action::Write(_))));
    assert_eq!(action(&perms, "clipboard/set", Some(text.clone())).unwrap_err().code, -32003);
    let perms = [Permission::ClipboardSet].into_iter().collect();
    assert!(matches!(action(&perms, "clipboard/set", Some(text.clone())), Ok(Action::Clipboard(_))));
    assert_eq!(action(&perms, "pane/write", Some(text.clone())).unwrap_err().code, -32003);
    assert!(matches!(action(&Permissions::new(), "notify", Some(text)), Ok(Action::Notify(_))));
}

#[test]
fn command_reserve_keeps_fifo_order_and_reports_full_and_disconnected() {
    let (input, queue) = bounded(CAPACITY);
    let mut process = Process { used: Default::default(), actions: Default::default(), input: Some(input), thread: thread::spawn(|| {}) };
    for _ in 0..CAPACITY - COMMAND_RESERVE { assert!(process.output(1, "output", 0)); }
    assert!(!process.output(1, "overflow", 0));
    for _ in 0..COMMAND_RESERVE { process.send("run", "title", None, || {}).unwrap(); }
    assert_eq!(process.send("extra", "title", None, || {}), Err(CommandError::Busy));
    for _ in 0..CAPACITY - COMMAND_RESERVE { assert!(queue.try_recv().unwrap().line.contains("pane/output")); }
    for _ in 0..COMMAND_RESERVE { assert!(queue.try_recv().unwrap().line.contains("command/run")); }
    assert!(queue.is_empty());
    drop(queue);
    assert_eq!(process.send("run", "", None, || {}), Err(CommandError::Stopped));
    process.stop();
    assert_eq!(process.send("run", "", None, || {}), Err(CommandError::Stopped));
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
        let notification = action(&Permissions::new(), "notify", Some(params.clone())).unwrap();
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

#[test]
fn removed_extension_cannot_deliver_pending_actions() {
    let source = crate::extension_actions::Source::default();
    let mut pending = crate::extension_actions::Pending::default();
    let (input, _rx) = bounded(CAPACITY);
    let mut process = Process { used: Default::default(), actions: source.clone(), input: Some(input), thread: thread::spawn(|| {}) };
    for _ in 0..17 {
        source.push(Action::Write("old".into()), false, |s| pending.push("same".into(), s)).unwrap();
    }
    source.push(Action::Clipboard("old".into()), false, |_| panic!()).unwrap();
    let mut count = 0;
    assert!(pending.drain(|_, _| count += 1));
    assert_eq!(count, 16);
    process.stop();
    process.thread.join().unwrap();
    pending.push("same".into(), source.clone());
    let fresh = crate::extension_actions::Source::default();
    fresh.push(Action::Write("new".into()), false, |s| pending.push("same".into(), s)).unwrap();
    let mut tail = Vec::new();
    assert!(!pending.drain(|_, action| tail.push(action)));
    assert_eq!(tail.len(), 1);
    assert!(matches!(&tail[0], Action::Write(text) if text == "new"));
    assert!(source.push(Action::Write("late".into()), false, |_| {}).is_err());
}

#[test]
fn command_reserve_covers_messages_waiting_for_stdin() {
    let (input, queue) = bounded(CAPACITY);
    let process = Process { used: Default::default(), actions: Default::default(), input: Some(input), thread: thread::spawn(|| {}) };
    let (out, blocked) = bounded(CAPACITY);
    for _ in 0..CAPACITY - COMMAND_RESERVE {
        assert!(process.output(1, "output", 0));
        out.try_send(queue.recv().unwrap()).unwrap();
    }
    assert!(!process.output(1, "extra", 0));
    let (errors, failed) = bounded(COMMAND_RESERVE);
    for window in 2..2 + COMMAND_RESERVE {
        let post = errors.clone();
        process.send("run", "title", None, move || post.send(window).unwrap()).unwrap();
        out.try_send(queue.recv().unwrap()).unwrap();
    }
    assert_eq!(blocked.len(), CAPACITY);
    assert_eq!(process.send("extra", "title", None, || {}), Err(CommandError::Busy));
    let mut bytes = Vec::new();
    for _ in 0..CAPACITY - COMMAND_RESERVE { blocked.recv().unwrap().write(&mut bytes).unwrap(); }
    assert!(String::from_utf8_lossy(&bytes).contains("pane/output"));
    bytes.clear();
    blocked.recv().unwrap().write(&mut bytes).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("command/run"));
    drop(out);
    drop(blocked);
    assert_eq!(failed.try_iter().collect::<Vec<_>>(), [3, 4, 5]);
    assert!(process.output(1, "resumed", 1));
    process.thread.join().unwrap();
}

#[test]
fn extension_stop_releases_blocked_stdin() {
    let (reader, writer) = std::io::pipe().unwrap();
    let mut inherited = reader.try_clone().unwrap();
    drop(reader);
    let (out, outgoing) = bounded(1);
    let (errors, failures) = bounded(1);
    let packet = Packet { line: "x".repeat(4 * 1024 * 1024), _credit: None, used: None, failed: Some(Box::new(move || { let _ = errors.send(()); })) };
    out.send(packet).unwrap();
    drop(out);
    let worker = start_writer(crate::Native::child_input(writer).unwrap(), outgoing).unwrap();
    inherited.read_exact(&mut [0]).unwrap();
    let (joined, done) = bounded(1);
    let cleanup = thread::spawn(move || { drop(worker); let _ = joined.send(()); });
    let closed = done.recv_timeout(Duration::from_secs(5));
    let failure = failures.recv_timeout(Duration::from_secs(2));
    drop(inherited);
    cleanup.join().unwrap();
    closed.unwrap();
    failure.unwrap();
}

#[test]
fn authorized_actions_reuse_decoded_text() {
    let perms: Permissions = [Permission::PaneWrite].into_iter().collect();
    let mut calls = 0;
    let mut bytes = 0;
    for _ in 0..1000 {
        let params = json!({"text": "n".repeat(65_536)});
        let (count, _, allocated) = crate::session_writer::allocations(|| {
            let Action::Write(text) = action(&perms, "pane/write", Some(params)).unwrap() else { panic!() };
            assert_eq!(text.len(), 65_536);
        });
        calls += count;
        bytes += allocated;
    }
    eprintln!("MEASURE actions allocations={calls} bytes={bytes}");
    assert_eq!((calls, bytes), (0, 0));
    assert_eq!(action(&perms, "pane/write", Some(json!({"text": 1}))).unwrap_err().code, -32602);
    assert_eq!(action(&Permissions::new(), "pane/write", None).unwrap_err().code, -32003);
}

#[test]
fn rpc_pipe_bytes_bound() {
    let mut incoming = Vec::new();
    let mut responses = Vec::new();
    let id = "x".repeat(900 * 1024);
    let input_bytes = Arc::default();
    let response_bytes = Arc::default();
    for _ in 0..128 {
        if let Ok(line) = Incoming::new(encode_request(&Request { id: json!(id), method: "test".into(), params: None }), &input_bytes) {
            incoming.push(line);
        }
        if let Ok(packet) = Packet::response(Response { id: json!(id), result: Ok(json!({})) }, &response_bytes) {
            responses.push(packet);
        }
    }
    let input = incoming.iter().map(|line| line.line.capacity()).sum::<usize>() * std::mem::size_of::<u8>();
    let replies = responses.iter().map(|p| p.line.capacity()).sum::<usize>() * std::mem::size_of::<u8>();
    eprintln!("rpc_input_bytes={input} rpc_response_bytes={replies}");
    assert!(input > 0 && replies > 0 && input <= 4 << 20 && replies <= 4 << 20);
    assert_eq!(input_bytes.load(std::sync::atomic::Ordering::Relaxed), input);
    assert_eq!(response_bytes.load(std::sync::atomic::Ordering::Relaxed), replies);
    assert!(Packet::control("shutdown".into()).write(&mut std::io::sink()).is_ok());
    responses.pop().unwrap().write(&mut std::io::sink()).unwrap();
    drop((responses, incoming));
    assert_eq!(input_bytes.load(std::sync::atomic::Ordering::Relaxed), 0);
    assert_eq!(response_bytes.load(std::sync::atomic::Ordering::Relaxed), 0);
}
