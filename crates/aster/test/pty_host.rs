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
