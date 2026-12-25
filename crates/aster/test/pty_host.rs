use super::*;

fn session(id: u64) -> SessionInfo {
    SessionInfo { id, profile_id: None, pid: 124, title: "Shell".into(), cwd: "work".into(), cols: 120, rows: 40 }
}

#[test]
fn restore_claims_saved_ids_once_leaving_unmatched_sessions_available() {
    let saved = [Some(2), None, Some(32), Some(3), Some(2)];
    let panes = match_sessions(&saved, vec![session(17), session(3), session(2), session(8)]);
    assert_eq!(panes, [Some(session(2)), None, None, Some(session(3)), None]);
    assert_eq!(match_sessions(&saved, Vec::new()), vec![None; saved.len()]);
}

#[test]
fn idle_exit_requires_thirty_continuous_seconds_without_clients_or_sessions() {
    let now = Instant::now();
    let mut idle = Idle::default();
    assert!(!idle.expired(now, true));
    assert!(!idle.expired(now + Duration::from_secs(29), true));
    assert!(!idle.expired(now + Duration::from_secs(30), false));
    assert!(!idle.expired(now + Duration::from_secs(31), true));
    assert!(!idle.expired(now + Duration::from_secs(60), true));
    assert!(idle.expired(now + Duration::from_secs(61), true));
}

#[test]
fn failed_adoption_preserves_earlier_sessions_and_installs_later_ones() {
    let sessions = [1,2,3].map(|id| (session(id),vec![id as u8],id));
    let mut installed = Vec::new();
    adopt_transferred(sessions, |info,replay,spawned| {
        assert_eq!((info.id,replay),(spawned,vec![spawned as u8]));
        if spawned == 2 { return Err(PlatformError::new(-1,"unavailable")); }
        installed.push(spawned);
        Ok(())
    });
    assert_eq!(installed,[1,3]);
}

#[test]
fn host_client_thread_failure_keeps_listener() {
    let clients = Arc::new(AtomicUsize::new(0));
    let live = ClientCount::enter(&clients);
    crate::worker::fail_after(0);
    assert!(start_client(&clients, || panic!()).is_err());
    assert_eq!(clients.load(Ordering::Acquire), 1);
    let (tx, rx) = std::sync::mpsc::channel();
    start_client(&clients, move || tx.send(()).unwrap()).unwrap();
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(live);
}

#[test]
fn active_host_waits_for_connections_without_polling_every_tenth_second() {
    let start = Instant::now();
    for attached in [true, false] {
        let mut idle = Idle::default();
        let mut now = start;
        let mut calls = 0;
        while now < start + Duration::from_secs(300) {
            assert!(!idle.expired(now, false));
            now += idle.accept_timeout(now, !attached && cfg!(target_os = "linux"));
            calls += 1;
        }
        assert_eq!(calls, if !attached && cfg!(target_os = "linux") { 3000 } else { 300 });
        eprintln!("host attached={attached} seconds=300 accept_timeouts={calls}");
    }
    let idle = Idle(Some(start));
    assert_eq!(idle.accept_timeout(start, true), POLL);
    assert_eq!(idle.accept_timeout(start + Duration::from_millis(29950), false), Duration::from_millis(50));
    assert_eq!(idle.accept_timeout(start + IDLE_TIMEOUT - Duration::from_nanos(1), false), Duration::from_millis(1));
    assert_eq!(idle.accept_timeout(start + IDLE_TIMEOUT, false), Duration::ZERO);
}

#[test]
fn failed_attach_cleanup_preserves_second_client() {
    use aster_platform::host::persistent::Connection;
    use aster_platform::Pty;
    use std::sync::mpsc::{channel, Sender};

    struct Shell(Sender<()>);
    impl Pty for Shell {
        fn pid(&self) -> u32 { 42 }
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) { self.0.send(()).unwrap(); }
    }

    for occupied in [false, true] {
        let host = Arc::new(Host::new(1));
        let (kill, killed) = channel();
        let (mut input, keys) = io::pipe().unwrap();
        let (output, _live) = io::pipe().unwrap();
        let (exit, wait) = channel();
        let shell = std::sync::Mutex::new(Some(Spawned {
            pty: Box::new(Shell(kill)), reader: Box::new(output), writer: Box::new(keys), raw: None,
            wait: Box::new(move || wait.recv().ok()),
        }));
        let shell = Arc::new(shell);
        let connect = |fail| {
            let (requests, send) = io::pipe().unwrap();
            let (receive, replies) = io::pipe().unwrap();
            let connection = Connection::new(Box::new(requests), Box::new(replies), move || {
                if fail { Err(io::ErrorKind::ConnectionReset.into()) } else { Ok(()) }
            });
            let host = host.clone();
            let shell = shell.clone();
            std::thread::spawn(move || {
                let _ = host.serve(connection, "test", &|_, _| Ok(shell.lock().unwrap().take().unwrap()));
            });
            Client::connect(Connection::new(Box::new(receive), Box::new(send), || Ok(())), "test")
        };
        let mut client = connect(true).unwrap();
        let request = SpawnRequest {
            system_console: false, command: "shell".into(), args: Vec::new(), cwd: None, env: Vec::new(),
            local_environment: None, cols: 80, rows: 24,
        };
        let id = client.spawn(&request, "Shell", "").unwrap();
        let mut owner = None;
        let result = attach_new(client, id, || {
            if occupied { owner = Some(connect(false)?.attach_detached(id)?.0); }
            connect(false)
        });
        assert!(matches!(result, Err(SpawnError::Failed(_))));
        if let Some(mut owner) = owner {
            assert!(killed.try_recv().is_err());
            owner.writer.write_all(b"live").unwrap();
            let mut received = [0; 4];
            input.read_exact(&mut received).unwrap();
            assert_eq!(&received, b"live");
            owner.pty.detach();
        } else {
            killed.try_recv().unwrap();
            assert!(connect(false).unwrap().list().unwrap().is_empty());
        }
        exit.send(0).unwrap();
    }
}

#[test]
fn handover_uses_the_validated_host_argument_tail() {
    for safe in [false, true] {
        let mut args = vec!["aster", "--pty-host", "endpoint", "--handover", "42"];
        if safe { args.insert(1, "--safe-mode"); }
        let mut args = crate::cli::arguments(args.into_iter().map(Into::into)).unwrap();
        assert_eq!(crate::take_safe_mode(&mut args), safe);
        assert_eq!(args[1], "endpoint");
        assert_eq!(handover_fd(&args[2..]).unwrap(), Some(42));
    }
    assert_eq!(handover_fd(&[]).unwrap(), None);
    assert!(handover_fd(&["--handover".into()]).is_err());
    assert!(handover_fd(&["--handover".into(), "invalid".into()]).is_err());
}

fn foreign() -> io::Error { io::Error::other(ForeignHost) }

#[test]
fn a_host_of_another_folder_is_refused_without_starting_a_second_one() {
    let known = AtomicBool::new(false);
    let pauses = std::cell::Cell::new(0);
    let refused = |known: &AtomicBool| establish(Some(|| panic!()), known, || Err::<(), _>(foreign()), |_| pauses.set(pauses.get() + 1));
    assert!(is_foreign(&refused(&known).unwrap_err()));
    assert_eq!(pauses.replace(0), 15);
    assert!(is_foreign(&refused(&known).unwrap_err()));
    assert_eq!(pauses.get(), 0);
    establish(Some(|| panic!()), &known, || Ok(()), |_| panic!()).unwrap();
    assert!(!known.load(Ordering::Relaxed));
}

#[test]
fn a_host_that_publishes_its_token_late_is_still_reached() {
    let known = AtomicBool::new(false);
    for absent in [false, true] {
        let attempts = std::cell::Cell::new(0);
        let started = std::cell::Cell::new(false);
        let result = establish(Some(|| { started.set(true); Ok(()) }), &known, || {
            attempts.set(attempts.get() + 1);
            match attempts.get() {
                1 if absent => Err(io::ErrorKind::NotFound.into()),
                1..=4 => Err(foreign()),
                _ => Ok(attempts.get()),
            }
        }, |_| {});
        assert_eq!(result.unwrap(), 5);
        assert_eq!(started.get(), absent);
    }
}

#[test]
fn the_notice_about_another_folder_is_shown_once() {
    let shown = AtomicBool::new(false);
    assert!(foreign_notice(&io::ErrorKind::PermissionDenied.into(), &shown).is_none());
    assert!(foreign_notice(&foreign(), &shown).is_some());
    assert!(foreign_notice(&foreign(), &shown).is_none());
}

#[test]
fn removing_the_program_leaves_the_host_of_another_copy_alone() {
    for error in [foreign(), io::ErrorKind::NotFound.into(), io::ErrorKind::ConnectionRefused.into()] { assert!(owns_no_sessions(&error), "{error}"); }
    for error in [io::Error::other("broken"), io::ErrorKind::PermissionDenied.into()] { assert!(!owns_no_sessions(&error), "{error}"); }
}
