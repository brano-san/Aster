use super::*;
use std::sync::mpsc::channel;
use std::time::Duration;

#[test]
fn duplex_pipe_serves_queries_and_accepts_legacy_commands() {
    let endpoint = format!(r"\\.\pipe\aster-instance-query-{}", std::process::id());
    let (tx, rx) = channel();
    let commands = listen_inner(endpoint.clone(), false, Arc::new(|| {}), Some(QuerySink { sender: tx, is_launch: |_| false })).unwrap();
    let worker = std::thread::spawn(move || {
        let query = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(query.request, "pane list");
        query.reply.send(Ok("большой ответ".repeat(8192))).unwrap();
    });
    assert_eq!(query_at(&endpoint, "pane list").unwrap(), "большой ответ".repeat(8192));
    worker.join().unwrap();
    OpenOptions::new().write(true).open(&endpoint).unwrap().write_all(b"window").unwrap();
    assert_eq!(commands.messages.recv_timeout(Duration::from_secs(5)).as_deref(), Ok("window"));
}

#[test]
fn the_first_listener_gets_messages_and_a_second_one_is_refused() {
    std::env::set_var("ASTER_INSTANCE", format!("aster-test-{}", std::process::id()));
    let (woke_tx, woke) = channel();
    let rx = listen(Arc::new(move || {
        let _ = woke_tx.send(());
    }))
    .expect("first listener");
    assert!(listen(Arc::new(|| {})).is_none(), "only one instance listens");
    for text in ["one", "two \u{442}\u{435}\u{441}\u{442}"] {
        assert!(send_at(&name(), text, &DelegatedScope::current().unwrap()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).as_deref(), Ok(text));
        assert!(woke.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}

#[test]
fn delegated_forwarding_checks_the_binary_user_and_actual_session() {
    let scope = DelegatedScope::current().expect("current scope");
    let endpoint = format!(r"\\.\pipe\aster-delegated-test-{}", std::process::id());
    let rx = listen_at(endpoint.clone(), true, Arc::new(|| {})).expect("private listener");
    let wrong_binary = DelegatedScope { image: scope.image.with_file_name("other-test-binary.exe"), ..scope.clone() };
    let wrong_user = DelegatedScope { owner: InstanceOwner { user: "S-1-0-0".into(), ..scope.owner.clone() }, ..scope.clone() };
    let wrong_session = DelegatedScope { owner: InstanceOwner { session: scope.owner.session.wrapping_add(1), ..scope.owner.clone() }, ..scope.clone() };
    for foreign in [&wrong_binary, &wrong_user, &wrong_session] {
        assert_ne!(scope.name(), foreign.name());
        assert!(!send_at(&endpoint, "wrong destination", foreign));
    }
    assert_ne!(name(), scope.name());
    assert!(send_at(&endpoint, "valid destination", &scope));
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).as_deref(), Ok("valid destination"));
}

#[test]
fn installation_stops_the_scoped_copy_when_another_instance_owns_the_legacy_pipe() {
    let folder = std::env::temp_dir().join(format!("aster-installation-ipc-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let installed = folder.join("installed.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &installed).unwrap();
    let ready = folder.join("ready");
    let mut child = std::process::Command::new(&installed)
        .args(["--exact", "instance::tests::installation_stop_test_child"])
        .env("ASTER_INSTALLATION_IPC_TEST_READY", &ready)
        .spawn().unwrap();
    let legacy = format!(r"\\.\pipe\aster-installation-ipc-test-{}", std::process::id());
    let other = listen_at(legacy.clone(), false, Arc::new(|| {})).unwrap();
    let start = Instant::now();
    while !ready.exists() {
        if start.elapsed() >= Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("installation test listener did not start");
        }
        assert!(child.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(10));
    }
    let stopped = stop_for_installation_at(&legacy, &installed, None);
    let exit = child.try_wait().unwrap();
    if exit.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    std::fs::remove_file(ready).unwrap();
    std::fs::remove_file(installed).unwrap();
    std::fs::remove_dir(folder).unwrap();
    assert!(exit.is_some_and(|status| status.success()));
    stopped.unwrap();
    assert!(matches!(other.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
}

#[test]
fn installation_stop_test_child() {
    let Some(ready) = std::env::var_os("ASTER_INSTALLATION_IPC_TEST_READY") else { return };
    let rx = delegated_listen(Arc::new(|| {})).unwrap();
    std::fs::write(ready, []).unwrap();
    assert_eq!(rx.messages.recv_timeout(Duration::from_secs(15)).as_deref(), Ok(aster_platform::INSTALLATION_QUIT));
}

#[test]
fn a_launch_written_before_accept_is_drained_after_the_client_closes() {
    let endpoint = format!(r"\\.\pipe\aster-instance-early-{}", std::process::id());
    let mut pipe = PipeIo::timed(create(&endpoint, true).unwrap(), 30_000).unwrap();
    OpenOptions::new().write(true).open(&endpoint).unwrap().write_all(b"early launch").unwrap();
    pipe.accept().unwrap();
    let mut message = String::new();
    std::io::Read::read_to_string(&mut pipe, &mut message).unwrap();
    assert_eq!(message, "early launch");
}

#[test]
fn stalled_query_clients_still_allow_a_launch_handoff() {
    let endpoint = format!(r"\\.\pipe\aster-instance-overflow-{}", std::process::id());
    let (tx, rx) = channel();
    let commands = listen_inner(endpoint.clone(), false, Arc::new(|| {}), Some(QuerySink { sender: tx, is_launch: |q| q == "forward" })).unwrap();
    let mut queries = Vec::new();
    let clients: Vec<_> = (0..8).map(|_| {
        let endpoint = endpoint.clone();
        let client = std::thread::spawn(move || query_at(&endpoint,"pane list"));
        queries.push(rx.recv_timeout(Duration::from_secs(5)).unwrap());
        client
    }).collect();
    let launch = {
        let endpoint = endpoint.clone();
        std::thread::spawn(move || query_at(&endpoint, "forward"))
    };
    let request = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(request.request, "forward");
    request.reply.send(Ok("accepted".into())).unwrap();
    assert_eq!(launch.join().unwrap().unwrap(), "accepted");
    assert!(query_at(&endpoint, "pane list").is_err());
    assert!(rx.try_recv().is_err());
    assert!(send_at(&endpoint, "window", &DelegatedScope::current().unwrap()));
    assert_eq!(commands.messages.recv_timeout(Duration::from_secs(5)).as_deref(),Ok("window"));
    for query in queries { query.reply.send(Ok(String::new())).unwrap(); }
    for client in clients { assert!(client.join().unwrap().is_ok()); }
}

#[test]
fn forwarding_requires_a_live_launch_receiver() {
    let endpoint = format!(r"\\.\pipe\aster-instance-closed-{}", std::process::id());
    drop(listen_at(endpoint.clone(), false, Arc::new(|| {})).unwrap());
    assert!(!send_at(&endpoint, "window", &DelegatedScope::current().unwrap()));
}

#[test]
fn forwarding_rejects_an_unexpected_integrity_level() {
    let mut scope = DelegatedScope::current().unwrap();
    let endpoint = format!(r"\\.\pipe\aster-instance-level-{}", std::process::id());
    let rx = listen_at(endpoint.clone(), true, Arc::new(|| {})).unwrap();
    scope.owner.integrity.clear();
    assert!(!send_at(&endpoint, "window", &scope));
    assert!(rx.try_recv().is_err());
}

#[test]
fn timed_out_read_drains_before_event_reuse() {
    use std::io::Read;
    let endpoint = format!(r"\\.\pipe\aster-timeout-{}", std::process::id());
    let mut pipe = PipeIo::timed(create(&endpoint, true).unwrap(), 0).unwrap();
    let mut client = OpenOptions::new().read(true).write(true).open(&endpoint).unwrap();
    pipe.accept().unwrap();
    let mut data = [0; 1];
    assert_eq!(pipe.read(&mut data).unwrap_err().kind(), io::ErrorKind::TimedOut);
    client.write_all(b"x").unwrap();
    pipe.set_timeout(Duration::from_secs(2));
    pipe.read_exact(&mut data).unwrap();
    assert_eq!(data, *b"x");
}

#[test]
fn the_listener_outlives_failures_to_open_the_next_pipe() {
    let mut failures = 3;
    let pauses = std::cell::RefCell::new(Vec::new());
    let opened = reopen(|| {
        if failures == 0 { return Ok("pipe"); }
        failures -= 1;
        Err(io::Error::from_raw_os_error(1450))
    }, |delay| pauses.borrow_mut().push(delay.as_millis()));
    assert_eq!(opened.unwrap(), "pipe");
    assert_eq!(*pauses.borrow(), [1, 2, 4]);
    let refused = reopen(|| Err::<(), _>(io::ErrorKind::InvalidInput.into()), |_| panic!());
    assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::InvalidInput);
}
