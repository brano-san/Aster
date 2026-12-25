use super::*;
use std::io::Write;
use std::sync::mpsc::Sender;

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
    let (input, _rx) = crate::host::input::channel(1);
    let entry = Arc::new(Entry { resize: Mutex::new(()), executing: Arc::default(), wait: Mutex::new(None), stop_reader: AtomicBool::new(false), closing: AtomicBool::new(false), master: None, pty: Box::new(Idle), input, state: Mutex::new(State {
        info: info.clone(), replay: Replay::default(), protected: None, protected_origin: None, attached: HashMap::new(), claimed: false, ended: false, exit: None,
    }) });
    host.sessions.lock().unwrap().insert(1, entry.clone());
    assert_eq!(host.list_sessions(true).as_slice(), std::slice::from_ref(&info));
    entry.state.lock().unwrap().attached.insert(9, crate::host_backlog::subscribe().0);
    assert!(host.list_sessions(true).is_empty());
    assert_eq!(host.list_sessions(false), [info]);
    let (mut read, replies) = io::pipe().unwrap();
    host.attach(entry.clone(), Box::new(io::empty()), Box::new(replies), Box::new(|| {}), Attachment::Detached, false).unwrap();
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
fn a_stale_token_gets_a_retryable_error_instead_of_a_silent_close() {
    let host = Arc::new(Host::new(12));
    let (requests, write) = io::pipe().unwrap();
    let (read, replies) = io::pipe().unwrap();
    let server = host.clone();
    let worker = std::thread::spawn(move || server.serve(Connection::new(Box::new(requests), Box::new(replies), || Ok(())), "fresh", &|_, _| panic!()));
    let error = Client::connect(Connection::new(Box::new(read), Box::new(write), || Ok(())), "stale").err().unwrap();
    assert!(!matches!(error.kind(), io::ErrorKind::Unsupported | io::ErrorKind::PermissionDenied), "{error:?}");
    assert_eq!(worker.join().unwrap().unwrap_err().kind(), io::ErrorKind::PermissionDenied);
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
    let replies = std::array::from_fn::<_, 3, _>(|_| sync_channel(1).1);
    let start = Instant::now();
    let mut times = [0, 960, 1920].into_iter();
    let mut budgets = Vec::new();
    let result = wait_for_flushes(&replies, start + Duration::from_secs(2), || start + Duration::from_millis(times.next().unwrap()), |_, left| {
        budgets.push(left);
        if budgets.len() == 3 { Err(RecvTimeoutError::Timeout) } else { Ok(()) }
    });
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(budgets, [2000, 1040, 80].map(Duration::from_millis));
}

#[test]
fn session_flush_handles_ready_and_expired_replies() {
    let (tx, rx) = sync_channel(1);
    tx.send(()).unwrap();
    let replies = [rx];
    let deadline = Instant::now();
    let expired = wait_for_flushes(&replies, deadline, || deadline + Duration::from_millis(1), |_, _| panic!("expired wait"));
    assert_eq!(expired.unwrap_err().kind(), io::ErrorKind::TimedOut);
    wait_for_flushes(&replies, deadline, || deadline, Receiver::recv_timeout).unwrap();
}

#[test]
fn full_input_queue_obeys_the_deadline_and_detects_disconnect() {
    let (sender, receiver) = crate::host::input::channel(1);
    let deadline = std::time::Instant::now();
    let credit = sender.reserve(1, deadline, || false).unwrap();
    sender.send(Input::Bytes(DATA, vec![1], Arc::default()), credit).unwrap();
    assert_eq!(flush_inputs([&sender], deadline).unwrap_err().kind(), io::ErrorKind::TimedOut);
    drop(receiver);
    assert!(matches!(sender.reserve(1, deadline, || false), Err(e) if e.kind() == io::ErrorKind::BrokenPipe));
}

#[test]
fn exited_host_shell_releases_reader_with_open_slave() {
    check_host_reader(true);
}

#[test]
fn host_reader_stops_without_handover_duplicate() {
    check_host_reader(false);
}

fn check_host_reader(duplicate: bool) {
    struct Held {
        duplicate: bool,
        entered: Sender<()>,
        wake: Sender<()>,
        blocked: Mutex<std::sync::mpsc::Receiver<()>>,
        released: Sender<()>,
    }
    impl Drop for Held {
        fn drop(&mut self) { let _ = self.released.send(()); }
    }
    impl Pty for Held {
        fn pid(&self) -> u32 { 4 }
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) {}
        fn handover_master(&self) -> Option<std::fs::File> { self.duplicate.then(|| std::fs::File::open("Cargo.toml").unwrap()) }
        fn host_readable(&self) -> io::Result<bool> {
            let _ = self.entered.send(());
            self.blocked.lock().unwrap().recv().map_err(|_| io::ErrorKind::BrokenPipe)?;
            Ok(false)
        }
        fn wake_host_reader(&self) { self.wake.send(()).unwrap(); }
    }
    let (entered, waiting) = channel();
    let (wake, blocked) = channel();
    let (released, dropped) = channel();
    let child = Held { duplicate, entered, wake, blocked: Mutex::new(blocked), released };
    let spawned = Spawned {
        pty: Box::new(child), reader: Box::new(io::empty()), writer: Box::new(io::sink()), raw: None,
        wait: Box::new(move || { waiting.recv_timeout(Duration::from_secs(4)).unwrap(); Some(0) }),
    };
    let host = Arc::new(Host::new(2));
    let info = SessionInfo { id: 1, pid: 4, profile_id: None, title: String::new(), cwd: String::new(), cols: 80, rows: 24 };
    let (_, entry) = host.install(info, Vec::new(), spawned).unwrap();
    let weak = Arc::downgrade(&entry);
    drop(entry);
    dropped.recv_timeout(Duration::from_secs(6)).unwrap();
    assert!(weak.upgrade().is_none());
    assert!(host.is_empty());
    assert!(host.transfer.try_write().is_ok());
    host.with_handover("test", |_, files| { assert!(files.is_empty()); Ok(()) }).unwrap();
}

struct TrackedChild {
    id: u32,
    events: Sender<(u32, &'static str)>,
    stop: Sender<()>,
}

impl Pty for TrackedChild {
    fn pid(&self) -> u32 { self.id }
    fn resize(&self, _: u16, _: u16) {}
    fn kill(&self) {
        self.events.send((self.id, "kill")).unwrap();
        self.stop.send(()).unwrap();
    }
}

impl Drop for TrackedChild {
    fn drop(&mut self) { let _ = self.events.send((self.id, "drop")); }
}

fn tracked_child(id: u32, events: Sender<(u32, &'static str)>) -> Spawned {
    let (stop, wait) = channel();
    Spawned {
        pty: Box::new(TrackedChild { id, stop, events: events.clone() }),
        reader: Box::new(io::empty()), writer: Box::new(io::sink()), raw: None,
        wait: Box::new(move || {
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            events.send((id, "wait")).unwrap();
            Some(0)
        }),
    }
}

#[test]
fn persistent_failed_spawn_reply_reaps_unannounced_child() {
    struct RejectSecondSpawn(usize);
    impl Write for RejectSecondSpawn {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if self.0 == 2 { return Err(io::ErrorKind::BrokenPipe.into()); }
            self.0 += 1;
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }
    let mut input = Vec::new();
    write_frame(&mut input, HELLO, b"token").unwrap();
    for option in ["1", "2"] {
        let mut payload = Vec::new();
        put(&mut payload, "");
        put(&mut payload, option);
        payload.extend(super::super::encode_request(&SpawnRequest::default()));
        write_frame(&mut input, SPAWN, &payload).unwrap();
    }
    let connection = Connection::new(Box::new(io::Cursor::new(input)), Box::new(RejectSecondSpawn(0)), || Ok(()));
    let host = Arc::new(Host::new(1));
    let (events, order) = channel();
    let result = host.serve(connection, "token", &|_, option| Ok(tracked_child(option.parse().unwrap(), events.clone())));
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    for id in [2, 1] {
        if id == 1 {
            assert_eq!(host.list_sessions(true).len(), 1);
            host.get(1).unwrap().pty.kill();
        }
        for action in ["kill", "wait", "drop"] {
            assert_eq!(order.recv_timeout(Duration::from_secs(5)).unwrap(), (id, action));
        }
    }
    assert!(host.is_empty());
    assert!(order.try_recv().is_err());
}

#[test]
fn failed_waiter_spawn_still_reaps_child() {
    let host = Arc::new(Host::new(2));
    let info = SessionInfo { id: 1, pid: 3, profile_id: None, title: String::new(), cwd: String::new(), cols: 80, rows: 24 };
    let (events, order) = channel();
    let result = host.install_with(info, Vec::new(), tracked_child(3, events), |_| Err(io::Error::other("no threads")));
    assert!(result.is_err());
    assert!(host.is_empty());
    for action in ["kill", "wait", "drop"] {
        assert_eq!(order.recv_timeout(Duration::from_secs(5)).unwrap(), (3, action));
    }
    assert!(order.try_recv().is_err());
}

#[test]
fn attachment_error_preserves_id_but_exit_without_code_is_final() {
    for (kind, payload, lost, code) in [(ERROR, vec![], Some(8), None), (EXIT, vec![1], Some(8), None),
        (EXIT, u32::MAX.to_le_bytes().to_vec(), None, None), (EXIT, 7u32.to_le_bytes().to_vec(), None, Some(7))] {
        let mut frames = Vec::new();
        write_frame(&mut frames, READY, &[]).unwrap();
        write_frame(&mut frames, READY, &42u32.to_le_bytes()).unwrap();
        write_frame(&mut frames, REPLAY, b"history").unwrap();
        write_frame(&mut frames, DATA, b"last").unwrap();
        write_frame(&mut frames, kind, &payload).unwrap();
        let connection = Connection::new(Box::new(io::Cursor::new(frames)), Box::new(io::sink()), || Ok(()));
        let (mut spawned, replay) = Client::connect(connection, "token").unwrap().attach(8).unwrap();
        assert_eq!(replay, b"history");
        let mut output = Vec::new();
        spawned.reader.read_to_end(&mut output).unwrap();
        assert_eq!(output, b"last");
        assert_eq!((spawned.wait)(), code);
        assert_eq!(spawned.pty.lost_host_session(), lost);
    }
}

#[test]
fn hosted_login_waits_for_a_negotiated_completion() {
    for supported in [false, true] {
        let (reader, mut wire) = io::pipe().unwrap();
        write_frame(&mut wire, READY, if supported { &[LOGIN_READY] } else { &[] }).unwrap();
        write_frame(&mut wire, READY, &12u32.to_le_bytes()).unwrap();
        write_frame(&mut wire, REPLAY, &[]).unwrap();
        let connection = Connection::new(Box::new(reader), Box::new(io::sink()), || Ok(()));
        let (spawned, _) = Client::connect(connection, "token").unwrap().attach_detached(1).unwrap();
        assert!(!spawned.pty.login_ready());
        if supported { write_frame(&mut wire, LOGIN_READY, &[]).unwrap(); }
        write_frame(&mut wire, EXIT, &0u32.to_le_bytes()).unwrap();
        assert_eq!((spawned.wait)(), Some(0));
        assert_eq!(spawned.pty.login_ready(), supported);
    }
}

#[test]
fn overrun_during_replay_revokes_old_commands_before_resume() {
    struct Child(Sender<&'static str>);
    impl Pty for Child {
        fn resize(&self, _: u16, _: u16) { self.0.send("resize").unwrap(); }
        fn kill(&self) { self.0.send("kill").unwrap(); }
        fn pid(&self) -> u32 { 4 }
    }
    let host = Host::new(1);
    let info = SessionInfo { id: 1, pid: 4, profile_id: None, title: String::new(), cwd: String::new(), cols: 80, rows: 24 };
    let (events, called) = channel();
    let (input, writes) = crate::host::input::channel(4);
    let entry = Arc::new(Entry { resize: Mutex::new(()), executing: Arc::default(), wait: Mutex::new(None), stop_reader: AtomicBool::new(false), closing: AtomicBool::new(false), master: None, pty: Box::new(Child(events)), input,
        state: Mutex::new(State { info, replay: Replay(vec![0; REPLAY_LIMIT].into()), protected: None, protected_origin: None,
            attached: HashMap::new(), claimed: false, ended: false, exit: None }) });
    let (old, mut requests) = io::pipe().unwrap();
    let (mut output, history) = io::pipe().unwrap();
    let (abort, aborted) = channel();
    let client = entry.clone();
    let first = Host::new(1);
    let old = std::thread::spawn(move || {
        let _ = first.attach(client, Box::new(old), Box::new(history), Box::new(move || { let _ = abort.send(()); }), Attachment::Detached, false);
    });
    assert_eq!(read_frame(&mut output).unwrap().unwrap().0, READY);
    {
        let mut state = entry.state.lock().unwrap();
        let data = Arc::from(vec![0; crate::host_backlog::LIMIT + 1]);
        state.attached.retain(|_, tx| tx.push(&data));
        assert!(state.attached.is_empty());
        state.replay = Replay::default();
    }
    let (mut resumed, wire) = io::pipe().unwrap();
    host.attach(entry.clone(), Box::new(io::empty()), Box::new(wire), Box::new(|| {}), Attachment::Detached, false).unwrap();
    assert_eq!(read_frame(&mut resumed).unwrap().unwrap().0, READY);
    let mut stale = Vec::new();
    write_frame(&mut stale, DATA, b"stale").unwrap();
    write_frame(&mut stale, RESIZE, &[20, 0, 30, 0]).unwrap();
    write_frame(&mut stale, KILL, &1u64.to_le_bytes()).unwrap();
    let _ = requests.write_all(&stale);
    drop(requests);
    old.join().unwrap();
    assert!(called.try_recv().is_err());
    assert!(writes.messages.try_recv().is_err());
    assert!(aborted.try_recv().is_ok());
    drop(output);
}

include!("allocations.rs");

fn protected_state() -> State {
    State {
        info: SessionInfo { id: 1, pid: 12, profile_id: None, title: String::new(), cwd: String::new(), cols: 80, rows: 24 },
        replay: Replay(VecDeque::with_capacity(REPLAY_LIMIT)), protected: Some(Default::default()), protected_origin: Some(1),
        attached: HashMap::new(), claimed: false, ended: false, exit: None,
    }
}

#[test]
fn unchanged_host_blocks_are_shared_after_protected_input() {
    let mut state = protected_state();
    let data = vec![b'x'; 64 * 1024];
    let mut calls = 0;
    let mut bytes = 0;
    for _ in 0..16 {
        let (first, original) = crate::host_backlog::subscribe();
        let (second, filtered) = crate::host_backlog::subscribe();
        state.attached.extend([(1, first), (2, second)]);
        let (count, _, allocated) = allocations(|| {
            for _ in 0..64 { state.publish(&data); }
        });
        calls += count;
        bytes += allocated;
        state.attached.clear();
        let mut addresses = Vec::new();
        original.drain(|block| { addresses.push(block.as_ptr()); Ok(()) }).unwrap();
        let mut index = 0;
        filtered.drain(|block| { assert_eq!(block, data); assert_eq!(block.as_ptr(), addresses[index]); index += 1; Ok(()) }).unwrap();
        assert_eq!(index, 64);
    }
    eprintln!("MEASURE host allocations={calls} bytes={bytes}");
}

#[test]
fn only_the_origin_receives_split_private_echo() {
    let mut state = protected_state();
    state.protected.as_mut().unwrap().begin_echo(b"private\r");
    let (a, origin) = crate::host_backlog::subscribe();
    let (b, other) = crate::host_backlog::subscribe();
    state.attached.extend([(1, a), (2, b)]);
    state.publish(b"pri");
    state.publish(b"vate\r\nvisible\r\n");
    state.attached.clear();
    let mut raw = Vec::new();
    let mut clean = Vec::new();
    origin.drain(|bytes| { raw.extend_from_slice(bytes); Ok(()) }).unwrap();
    other.drain(|bytes| { clean.extend_from_slice(bytes); Ok(()) }).unwrap();
    assert_eq!(raw, b"private\r\nvisible\r\n");
    assert_eq!(clean, state.replay.snapshot());
    assert!(!clean.windows(7).any(|s| s == b"private"));
}

fn host_entry(pty: Box<dyn Pty>, input: crate::host::input::Queue<Input>) -> Arc<Entry> {
    let info = SessionInfo { id: 1, pid: 4, profile_id: None, title: String::new(), cwd: String::new(), cols: 80, rows: 24 };
    Arc::new(Entry { resize: Mutex::new(()), executing: Arc::default(), wait: Mutex::new(None), stop_reader: AtomicBool::new(false), closing: AtomicBool::new(false), master: None, pty, input,
        state: Mutex::new(State { info, replay: Replay::default(), protected: None, protected_origin: None,
            attached: HashMap::new(), claimed: false, ended: false, exit: None }) })
}

#[test]
fn concurrent_resizes_match_session_info() {
    struct Child(Sender<u16>, Mutex<std::sync::mpsc::Receiver<()>>);
    impl Pty for Child {
        fn resize(&self, cols: u16, _: u16) {
            self.0.send(cols).unwrap();
            if cols == 90 { self.1.lock().unwrap().recv().unwrap(); }
        }
        fn kill(&self) {}
        fn pid(&self) -> u32 { 4 }
    }
    let resize = |entry: Arc<Entry>, kind, cols| {
        let mut data = Vec::new();
        write_frame(&mut data, kind, &[cols,0,24,0]).unwrap();
        Host::attached(1, 1, &entry, Arc::default(), &mut &data[..]).unwrap();
    };
    let (release, gate) = channel();
    let (events, called) = channel();
    let entry = host_entry(Box::new(Child(events, Mutex::new(gate))), crate::host::input::channel(1).0);
    let first = entry.clone();
    let a = std::thread::spawn(move || resize(first, RESIZE, 90));
    assert_eq!(called.recv().unwrap(), 90);
    let serialized = entry.resize.try_lock().is_err();
    assert_eq!(entry.state.lock().unwrap().info.cols, 90);
    let second = entry.clone();
    let b = std::thread::spawn(move || resize(second, FORCE_RESIZE, 100));
    release.send(()).unwrap();
    a.join().unwrap();
    b.join().unwrap();
    assert!(serialized);
    assert_eq!(called.try_iter().collect::<Vec<_>>(), [99, entry.state.lock().unwrap().info.cols]);
}

#[test]
fn incoming_legacy_frames_have_bounded_blocks() {
    struct Child;
    impl Pty for Child {
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) {}
        fn pid(&self) -> u32 { 4 }
    }
    let (tx, rx) = crate::host::input::channel(16);
    let entry = host_entry(Box::new(Child), tx);
    let mut wire = Vec::new();
    for kind in [DATA, RAW_DATA] {
        write_frame(&mut wire, kind, &vec![42; 524288]).unwrap();
    }
    Host::attached(1, 1, &entry, Arc::default(), &mut &wire[..]).unwrap();
    let blocks: Vec<_> = rx.messages.try_iter().map(|(message, _)| match message {
        Input::Bytes(_, bytes, _) => bytes.len(),
        _ => panic!(),
    }).collect();
    println!("input_bytes={} frames={} largest={}", blocks.iter().sum::<usize>(), blocks.len(), blocks.iter().max().unwrap());
    assert_eq!(blocks, [524288; 2]);
}

#[test]
fn legacy_frame_stays_contiguous_across_attachments() {
    struct Child;
    impl Pty for Child {
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) {}
        fn pid(&self) -> u32 { 4 }
    }
    let (tx, rx) = crate::host::input::channel(16);
    let entry = host_entry(Box::new(Child), tx);
    let mut wire = Vec::new();
    write_frame(&mut wire, DATA, &vec![1; super::super::MAX_FRAME]).unwrap();
    Host::attached(1, 1, &entry, Arc::default(), &mut &wire[..]).unwrap();
    let mut count = 0;
    let mut capacity = 0;
    for (message, _) in rx.messages.try_iter() {
        let Input::Bytes(_, bytes, _) = message else { panic!() };
        count += 1;
        capacity += bytes.capacity();
    }
    let peak = capacity + if count > 1 { super::super::MAX_FRAME } else { 0 };
    eprintln!("MEASURE host_messages={count} queued={capacity} payload_peak={peak}");
    assert_eq!((count, capacity), (1, super::super::MAX_FRAME));
    wire.clear();
    write_frame(&mut wire, RAW_DATA, &vec![1; 131072]).unwrap();
    Host::attached(1, 1, &entry, Arc::default(), &mut &wire[..]).unwrap();
    let (Input::Bytes(_, first, _), _credit) = rx.messages.recv().unwrap() else { panic!() };
    wire.clear();
    write_frame(&mut wire, DATA, &[2]).unwrap();
    let mut output = Vec::new();
    for chunk in first.chunks(65536) {
        if output.is_empty() { Host::attached(1, 2, &entry, Arc::default(), &mut &wire[..]).unwrap(); }
        output.extend_from_slice(chunk);
    }
    let (Input::Bytes(_, second, _), _) = rx.messages.recv().unwrap() else { panic!() };
    output.extend(second);
    assert_eq!(output.len(), 131073);
    assert_eq!(&output[131071..], [1,2]);
}

#[test]
fn host_waits_for_capacity_and_thaw() {
    let host = Host::new(1);
    let stopped = AtomicBool::new(false);
    host.freezing.store(true, Ordering::Release);
    let (wake, ready) = channel();
    let mut waits = 0;
    host.until_resumed(&stopped, (), |()| {
        waits += 1;
        if waits == 2 { stopped.store(true, Ordering::Release); }
    });
    assert_eq!(waits, 2);
    stopped.store(false, Ordering::Release);
    std::thread::scope(|s| {
        let run = || {
            FREEZE_WATCH.set(Some(wake));
            host.wait_until_thawed(&stopped);
        };
        let reader = s.spawn(run);
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        {
            let _guard = host.paused.lock().unwrap();
            host.resumed.notify_all();
        }
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(!reader.is_finished());
        host.thaw();
        reader.join().unwrap();
    });
    eprintln!("MEASURE injected_handover_waits={waits}");
}

#[test]
fn replay_capacity_irregular() {
    let mut peak = 0;
    for size in [6000, 8191] {
        let mut ring = Replay::default();
        for step in 0..(REPLAY_LIMIT * 3 / size) {
            ring.push(&vec![step as u8; size]);
            assert_eq!(ring.0.back(), Some(&(step as u8)));
            let first = ((step + 1) * size).saturating_sub(REPLAY_LIMIT) / size;
            assert_eq!(ring.0.front(), Some(&(first as u8)));
        }
        let bytes = ring.0.capacity() * size_of::<u8>();
        eprintln!("replay_chunk={size} capacity_bytes={bytes}");
        peak = peak.max(bytes);
    }
    assert!(peak <= REPLAY_LIMIT);
}

#[test]
fn restored_replay_discards_excess_and_keeps_small_buffers_lazy() {
    let mut bytes = vec![1; REPLAY_LIMIT + 1];
    bytes[0] = 9;
    let mut replay = Replay::restore(bytes);
    assert_eq!(replay.snapshot(), vec![1; REPLAY_LIMIT]);
    assert!(replay.0.capacity() <= REPLAY_LIMIT);
    replay.push(&vec![2; REPLAY_LIMIT + 1]);
    assert_eq!(replay.snapshot(), vec![2; REPLAY_LIMIT]);
    assert_eq!(Replay::restore(Vec::new()).0.capacity(), 0);
}

struct Silent;
impl Pty for Silent {
    fn resize(&self, _: u16, _: u16) { panic!("revoked resize"); }
    fn kill(&self) {}
    fn pid(&self) -> u32 { 4 }
}

#[test]
fn revoked_resize_cannot_update_session_or_pty() {
    let entry = host_entry(Box::new(Silent), crate::host::input::channel(1).0);
    for kind in [RESIZE, FORCE_RESIZE] {
        let control = Arc::new(crate::host_backlog::Control::default());
        let before = control.clone();
        RESIZE_WAIT.set(Some(Box::new(move || before.revoke())));
        let mut wire = Vec::new();
        write_frame(&mut wire, kind, &[99,0,50,0]).unwrap();
        Host::attached(1, 1, &entry, control, &mut &wire[..]).unwrap();
        assert_eq!(entry.state.lock().unwrap().info.cols, 80);
    }
}

#[test]
fn stalled_body_releases_budget_for_second_attachment() {
    use std::time::Instant;
    let (tx, rx) = crate::host::input::channel(16);
    let entry = host_entry(Box::new(Silent), tx);
    struct Stalled;
    impl Read for Stalled {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            let now = Instant::now();
            let Some(left) = body_timeout(now)? else { return Err(io::ErrorKind::UnexpectedEof.into()) };
            assert!(left < Duration::from_secs(2));
            body_timeout(now + left + Duration::from_millis(1))?;
            panic!()
        }
    }
    let mut payload = vec![DATA];
    payload.extend_from_slice(&((super::super::MAX_FRAME + 1) as u32).to_le_bytes());
    payload.push(super::super::PROTOCOL_VERSION);
    payload.resize(1024, 1);
    let result = Host::attached(1, 1, &entry, Arc::default(), &mut payload.as_slice().chain(Stalled));
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(body_timeout(Instant::now()).unwrap(), None);
    let mut next = Vec::new();
    write_frame(&mut next, DATA, &[7]).unwrap();
    Host::attached(1, 2, &entry, Arc::default(), &mut &next[..]).unwrap();
    assert!(matches!(rx.messages.try_recv(), Ok((Input::Bytes(_, bytes, _), _)) if bytes == [7]));
}

#[test]
fn listener_pressure_preserves_session_and_replay() {
    struct Child;
    impl Pty for Child {
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) {}
        fn pid(&self) -> u32 { 4 }
    }
    let host = Arc::new(Host::new(12));
    let (input, _rx) = crate::host::input::channel(16);
    let entry = host_entry(Box::new(Child), input);
    entry.state.lock().unwrap().replay.push(b"retained");
    host.sessions.lock().unwrap().insert(1, entry);
    let (requests, write) = io::pipe().unwrap();
    let (read, replies) = io::pipe().unwrap();
    let server = host.clone();
    let worker = std::thread::spawn(move || {
        let mut retry = crate::accept::AcceptRetry::default();
        let mut delays = Vec::new();
        let mut attempts = [Err(io::ErrorKind::OutOfMemory.into()), Err(io::ErrorKind::ConnectionReset.into()),
            Ok(Some(Connection::new(Box::new(requests), Box::new(replies), || Ok(()))))].into_iter();
        loop {
            let accepted = retry.poll(|| attempts.next().unwrap(), |d| delays.push(d.as_millis()), |_| {}).unwrap();
            if let Some(connection) = accepted {
                assert_eq!(delays, [1,2]);
                return server.serve(connection, "token", &|_, _| panic!());
            }
        }
    });
    let client = Client::connect(Connection::new(Box::new(read), Box::new(write), || Ok(())), "token").unwrap();
    let (spawned, replay) = client.attach(1).unwrap();
    assert_eq!(replay, b"retained");
    assert_eq!(spawned.pty.pid(), 4);
    spawned.pty.detach();
    worker.join().unwrap().unwrap();
    assert_eq!(host.list_sessions(true)[0].id, 1);
}

#[test]
fn retired_or_final_tail_is_delivered_once_before_subscribing() {
    for expire in [true, false] {
        let mut state = protected_state();
        state.protected.as_mut().unwrap().protect(b"private");
        let (first, original) = crate::host_backlog::subscribe();
        let (second, filtered) = crate::host_backlog::subscribe();
        state.attached.extend([(1, first), (2, second)]);
        state.publish(b"pri");
        let now = std::time::Instant::now();
        state.retire(now);
        assert!(state.replay.snapshot().is_empty());
        if expire { state.retire(now + Duration::from_secs(61)); } else { state.finish_filter(); }
        let (third, joined) = crate::host_backlog::subscribe();
        state.attached.insert(3, third);
        let mut replay = state.replay.snapshot();
        assert_eq!(replay, b"<secret>");
        state.finish_filter();
        state.publish(b"next");
        state.attached.clear();
        let mut direct = Vec::new();
        let mut other = Vec::new();
        original.drain(|bytes| { direct.extend_from_slice(bytes); Ok(()) }).unwrap();
        filtered.drain(|bytes| { other.extend_from_slice(bytes); Ok(()) }).unwrap();
        joined.drain(|bytes| { replay.extend_from_slice(bytes); Ok(()) }).unwrap();
        assert_eq!(direct, b"prinext");
        assert_eq!(other, b"<secret>next");
        assert_eq!(replay, other);
        assert_eq!(state.replay.snapshot(), other);
    }
}

#[test]
fn fresh_replay_then_small_live_chunks_batch_once() {
    let mut frames = Vec::new();
    write_frame(&mut frames, READY, &[]).unwrap();
    write_frame(&mut frames, READY, &42u32.to_le_bytes()).unwrap();
    write_frame(&mut frames, REPLAY, &[7; 8192]).unwrap();
    for byte in 0..64 { write_frame(&mut frames, DATA, &[byte; 32]).unwrap(); }
    write_frame(&mut frames, EXIT, &0u32.to_le_bytes()).unwrap();
    let connection = Connection::new(Box::new(io::Cursor::new(frames)), Box::new(io::sink()), || Ok(()));
    let mut spawned = Client::connect(connection, "token").unwrap().attach_fresh(8).unwrap();
    assert_eq!((spawned.wait)(), Some(0));
    let mut buffer = Vec::new();
    assert_eq!(crate::host::read_output(&mut *spawned.reader, &mut buffer).unwrap(), 8192);
    assert_eq!(buffer, [7; 8192]);
    assert_eq!(crate::host::read_output(&mut *spawned.reader, &mut buffer).unwrap(), 2048);
    assert_eq!(buffer, (0..64).flat_map(|byte| [byte; 32]).collect::<Vec<_>>());
    assert_eq!(crate::host::read_output(&mut *spawned.reader, &mut buffer).unwrap(), 0);
}

#[test]
fn handover_waits_for_killed_sessions_to_be_reaped() {
    struct Dying;
    impl Pty for Dying {
        fn pid(&self) -> u32 { 5 }
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) {}
        fn handover_master(&self) -> Option<std::fs::File> { Some(std::fs::File::open("Cargo.toml").unwrap()) }
    }
    let (reap, reaped) = channel::<()>();
    let spawned = Spawned {
        pty: Box::new(Dying), reader: Box::new(io::empty()), writer: Box::new(io::sink()), raw: None,
        wait: Box::new(move || { reaped.recv_timeout(Duration::from_secs(5)).unwrap(); Some(137) }),
    };
    let host = Arc::new(Host::new(2));
    let info = SessionInfo { id: 1, pid: 5, profile_id: None, title: String::new(), cwd: String::new(), cols: 80, rows: 24 };
    let (_, entry) = host.install(info, Vec::new(), spawned).unwrap();
    entry.state.lock().unwrap().ended = true;
    entry.pty.kill();
    let error = host.with_handover("test", |_, _| panic!("an unreaped shell would be left behind")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    drop(entry);
    reap.send(()).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !host.is_empty() && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(10)); }
    host.with_handover("test", |bundle, files| { assert!(bundle.sessions.is_empty() && files.is_empty()); Ok(()) }).unwrap();
}

struct Flood { read: Arc<AtomicU64>, limit: u64, ended: Arc<AtomicBool>, gate: Option<std::sync::mpsc::Receiver<()>> }

impl Read for Flood {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if let Some(gate) = self.gate.take() { let _ = gate.recv(); }
        let read = self.read.load(Ordering::Acquire);
        if self.ended.load(Ordering::Acquire) || read == self.limit { return Ok(0); }
        let n = out.len().min((self.limit - read) as usize);
        for (offset, byte) in out[..n].iter_mut().enumerate() { *byte = ((read + offset as u64) % 251) as u8; }
        self.read.fetch_add(n as u64, Ordering::Release);
        Ok(n)
    }
}

struct FloodShell { events: Sender<Vec<u8>>, ended: Arc<AtomicBool>, exit: Sender<()> }

impl Pty for FloodShell {
    fn resize(&self, cols: u16, rows: u16) { self.events.send(vec![cols as u8, rows as u8]).unwrap(); }
    fn kill(&self) { self.ended.store(true, Ordering::Release); let _ = self.exit.send(()); }
    fn pid(&self) -> u32 { 4 }
    fn handover_master(&self) -> Option<std::fs::File> { Some(std::fs::File::open("Cargo.toml").unwrap()) }
}

struct FloodInput(Sender<Vec<u8>>);

impl Write for FloodInput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> { self.0.send(bytes.to_vec()).unwrap(); Ok(bytes.len()) }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

struct Flooded {
    host: Arc<Host>,
    client: Option<Spawned>,
    read: Arc<AtomicU64>,
    ended: Arc<AtomicBool>,
    exit: Sender<()>,
    events: std::sync::mpsc::Receiver<Vec<u8>>,
    server: std::thread::JoinHandle<io::Result<()>>,
}

fn flooded(limit: u64) -> Flooded {
    let host = Arc::new(Host::new(12));
    let (requests, write) = io::pipe().unwrap();
    let (read, replies) = io::pipe().unwrap();
    let (count, ended) = (Arc::<AtomicU64>::default(), Arc::<AtomicBool>::default());
    let (events, seen) = channel();
    let (exit, exited) = channel();
    let (go, gate) = channel();
    let shell = Spawned {
        pty: Box::new(FloodShell { events: events.clone(), ended: ended.clone(), exit: exit.clone() }),
        reader: Box::new(Flood { read: count.clone(), limit, ended: ended.clone(), gate: Some(gate) }),
        writer: Box::new(FloodInput(events)), raw: None, wait: Box::new(move || { let _ = exited.recv(); Some(0) }),
    };
    let shell = Mutex::new(Some(shell));
    let server = host.clone();
    let server = std::thread::spawn(move || server.serve(Connection::new(Box::new(requests), Box::new(replies), || Ok(())), "token", &|_, _| Ok(shell.lock().unwrap().take().unwrap())));
    let mut client = Client::connect(Connection::new(Box::new(read), Box::new(write), || Ok(())), "token").unwrap();
    let id = client.spawn(&SpawnRequest::default(), "flood", "").unwrap();
    let client = client.attach_fresh(id).unwrap();
    drop(go);
    Flooded { host, client: Some(client), read: count, ended, exit, events: seen, server }
}

fn settled(read: &AtomicU64) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut last = 0;
    loop {
        assert!(Instant::now() < deadline, "output is not paced");
        std::thread::sleep(Duration::from_millis(120));
        let now = read.load(Ordering::Acquire);
        if now != 0 && now == last { return now; }
        last = now;
    }
}

#[test]
fn steady_output_faster_than_the_client_arrives_complete() {
    const TOTAL: u64 = 24 * 1024 * 1024;
    let mut flood = flooded(TOTAL);
    let mut client = flood.client.take().unwrap();
    let mut buffer = vec![0; 256 * 1024];
    let mut received = 0u64;
    while received < TOTAL {
        let n = client.reader.read(&mut buffer).unwrap();
        assert_ne!(n, 0, "the attachment ended after {received} bytes");
        assert!(buffer[..n].iter().enumerate().all(|(offset, &byte)| byte == ((received + offset as u64) % 251) as u8));
        received += n as u64;
        std::thread::sleep(Duration::from_micros(300));
    }
    flood.exit.send(()).unwrap();
    assert_eq!((client.wait)(), Some(0));
    flood.server.join().unwrap().unwrap();
}

#[test]
fn a_paced_shell_still_takes_input_resize_handover_and_detach() {
    let mut flood = flooded(u64::MAX);
    let paused = settled(&flood.read);
    let mut client = flood.client.take().unwrap();
    client.writer.write_all(b"\x03").unwrap();
    assert_eq!(flood.events.recv_timeout(Duration::from_secs(1)).unwrap(), b"\x03");
    client.pty.resize(90, 40);
    assert_eq!(flood.events.recv_timeout(Duration::from_secs(1)).unwrap(), [90, 40]);
    let start = Instant::now();
    assert_eq!(flood.host.with_handover("test", |_, _| panic!()).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert!(start.elapsed() < Duration::from_secs(1));
    let resumed = settled(&flood.read);
    assert!(resumed < paused + 4 * 1024 * 1024);
    drop(client);
    let deadline = Instant::now() + Duration::from_secs(2);
    while flood.read.load(Ordering::Acquire) < resumed + 8 * 1024 * 1024 {
        assert!(Instant::now() < deadline, "output stays paced after the detach");
        std::thread::yield_now();
    }
    flood.ended.store(true, Ordering::Release);
    flood.exit.send(()).unwrap();
    flood.server.join().unwrap().unwrap();
}

#[test]
fn killing_a_paced_shell_does_not_wait_for_the_client() {
    let flood = flooded(u64::MAX);
    settled(&flood.read);
    let start = Instant::now();
    flood.client.as_ref().unwrap().pty.kill();
    while !flood.host.is_empty() {
        assert!(start.elapsed() < Duration::from_secs(1), "the killed shell stays registered");
        std::thread::sleep(Duration::from_millis(5));
    }
}
