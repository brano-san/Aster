use super::*;

#[test]
fn v1_fixture_frames_cover_attach_resize_detach_kill_and_output() {
    let session = 0x0807060504030201u64.to_le_bytes();
    let fixtures: &[(u8, &[u8], &[u8])] = &[
        (ATTACH, &session, &[8,9,0,0,0,1,1,2,3,4,5,6,7,8]),
        (RESIZE, &[200,0,60,0], &[4,5,0,0,0,1,200,0,60,0]),
        (DETACH, &session, &[9,9,0,0,0,1,1,2,3,4,5,6,7,8]),
        (KILL, &session, &[5,9,0,0,0,1,1,2,3,4,5,6,7,8]),
        (DATA, b"\x1b[0m\r\n", &[3,7,0,0,0,1,27,91,48,109,13,10]),
    ];
    for &(kind, payload, wire) in fixtures {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, kind, payload).unwrap();
        assert_eq!(bytes, wire);
        assert_eq!(read_frame(&mut &wire[..]).unwrap(), Some((kind, payload.to_vec())));
    }
}

#[test]
fn incompatible_or_unversioned_host_cannot_receive_a_spawn() {
    for reply in [vec![2,2,0,0,0,2,16], vec![2,1,0,0,0,16], vec![2,0,0,0,0], vec![]] {
        let (mut sent, output) = io::pipe().unwrap();
        let conn = Connection::new(Box::new(io::Cursor::new(reply)), Box::new(output), || Ok(()));
        assert_eq!(Client::connect(conn, "auth").err().unwrap().kind(), io::ErrorKind::Unsupported);
        assert_eq!(read_frame(&mut sent).unwrap(), Some((HELLO, b"auth".to_vec())));
        assert!(read_frame(&mut sent).unwrap().is_none());
    }
}

#[test]
fn session_lists_round_trip_and_reject_truncated_records() {
    let sessions = [
        SessionInfo { id: 0xaabb_ccdd_1122_3344, pid: 1, profile_id: Some("example".into()), title: "Оболочка".into(), cwd: "D:\\Проект".into(), cols: 120, rows: 38 },
        SessionInfo { id: 28, pid: u32::MAX, profile_id: None, title: String::new(), cwd: String::new(), cols: 75, rows: 20 },
    ];
    let encoded = encode_sessions(&sessions, true);
    assert!(decode_sessions(&encode_sessions(&sessions, false), false).unwrap().iter().all(|s| s.profile_id.is_none()));
    assert_eq!(decode_sessions(&encoded, true).as_deref(), Some(sessions.as_slice()));
    assert_eq!(decode_sessions(&encode_sessions(&[], true), true), Some(Vec::new()));
    assert_eq!(decode_sessions(&encoded[..encoded.len() - 1], true), None);
    assert_eq!(decode_sessions(&[0xff; 20], true), None);
}

#[test]
fn detached_list_and_attach_recheck_live_ownership() {
    struct Idle;
    impl Pty for Idle {
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) {}
        fn pid(&self) -> u32 { 12 }
    }
    let host = Host::new(1);
    let info = SessionInfo { id: 1, pid: 12, profile_id: None, title: "shell".into(), cwd: String::new(), cols: 80, rows: 24 };
    let (input, _rx) = sync_channel(1);
    let entry = Arc::new(Entry { master: None, pty: Box::new(Idle), input, state: Mutex::new(State {
        info: info.clone(), replay: Replay::default(), protected: None, protected_origin: None, attached: HashMap::new(), ended: false, exit: None,
    }) });
    host.sessions.lock().unwrap().insert(1, entry.clone());
    assert_eq!(host.list_sessions(true).as_slice(), std::slice::from_ref(&info));
    entry.state.lock().unwrap().attached.insert(9, sync_channel(1).0);
    assert!(host.list_sessions(true).is_empty());
    assert_eq!(host.list_sessions(false), [info]);
    let (mut read, replies) = io::pipe().unwrap();
    host.attach(1, entry.clone(), Box::new(io::empty()), Box::new(replies), Box::new(|| {}), Attachment::Detached).unwrap();
    assert_eq!(read_frame(&mut read).unwrap().unwrap().0, ERROR);
    assert_eq!(entry.state.lock().unwrap().attached.len(), 1);
}

#[test]
fn replay_keeps_exactly_two_mebibytes_after_wrapping_and_large_chunks() {
    let mut replay = Replay::default();
    replay.push(&vec![b'a'; REPLAY_LIMIT - 1]);
    replay.push(b"bcde");
    let snapshot = replay.snapshot();
    assert_eq!(snapshot.len(), REPLAY_LIMIT);
    assert!(snapshot[..REPLAY_LIMIT - 4].iter().all(|&byte| byte == b'a'));
    assert_eq!(&snapshot[REPLAY_LIMIT - 4..], b"bcde");

    let mut chunk = vec![b'z'; REPLAY_LIMIT + 3];
    chunk[..3].copy_from_slice(b"old");
    replay.push(&chunk);
    assert_eq!(replay.snapshot(), chunk[3..]);
}

#[test]
fn a_quick_shell_exit_can_be_attached_with_its_output() {
    struct Finished;
    impl Pty for Finished {
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) {}
        fn pid(&self) -> u32 { 42 }
    }
    let host = Arc::new(Host::new(12));
    let (requests, write) = io::pipe().unwrap();
    let (read, replies) = io::pipe().unwrap();
    let server = host.clone();
    let worker = std::thread::spawn(move || server.serve(Connection::new(Box::new(requests), Box::new(replies), || Ok(())), "token", &|_, _| {
        Ok(Spawned { pty: Box::new(Finished), reader: Box::new(io::Cursor::new(b"completed")), writer: Box::new(io::sink()), raw: None, wait: Box::new(|| Some(17)) })
    }));
    let mut client = Client::connect(Connection::new(Box::new(read), Box::new(write), || Ok(())), "token").unwrap();
    let id = client.spawn(&SpawnRequest::default(), "Quick shell", "").unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !host.is_empty() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    let (spawned, replay) = client.attach(id).unwrap();
    assert_eq!(replay, b"completed");
    assert_eq!((spawned.wait)(), Some(17));
    worker.join().unwrap().unwrap();
}

#[test]
fn session_flushes_share_an_absolute_deadline() {
    let (a, ar) = sync_channel(1);
    let (b, br) = sync_channel(1);
    let (c, cr) = sync_channel(1);
    let start = std::time::Instant::now();
    let worker = std::thread::spawn(move || {
        for request in [ar,br,cr] {
            let Input::Flush(ack) = request.recv().unwrap() else { panic!() };
            std::thread::sleep(Duration::from_millis(960));
            let _ = ack.send(());
        }
    });
    let result = flush_inputs([&a,&b,&c], start + Duration::from_secs(2));
    let elapsed = start.elapsed();
    worker.join().unwrap();
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(elapsed < Duration::from_millis(2700), "{elapsed:?}");
}

#[test]
fn full_input_queue_obeys_the_deadline_and_detects_disconnect() {
    let (sender, receiver) = sync_channel(1);
    let deadline = std::time::Instant::now();
    queue_input(&sender, Input::Bytes(DATA, vec![1]), deadline).unwrap();
    assert_eq!(flush_inputs([&sender], deadline).unwrap_err().kind(), io::ErrorKind::TimedOut);
    drop(receiver);
    assert_eq!(queue_input(&sender, Input::Bytes(DATA, vec![2]), deadline).unwrap_err().kind(), io::ErrorKind::BrokenPipe);
}
