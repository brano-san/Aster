use super::*;

#[test]
fn replacing_a_route_revokes_only_its_pending_openings() {
    let incoming = Openings::default();
    incoming.register("0.0.0.0", 22, "first", 1);
    incoming.register("::", 23, "other", 2);
    let (_, _, first) = incoming.target("127.0.0.1", 22).unwrap();
    let (_, _, other) = incoming.target("::1", 23).unwrap();
    let agent = incoming.agent.subscribe();
    incoming.register("0.0.0.0", 22, "new", 3);
    assert!(first.has_changed().is_err());
    let (host, port, current) = incoming.target("127.0.0.1", 22).unwrap();
    assert_eq!((host.as_str(), port), ("new", 3));
    assert!(!current.has_changed().unwrap());
    incoming.remove("0.0.0.0", 22);
    assert!(current.has_changed().is_err());
    assert!(incoming.target("127.0.0.1", 22).is_none());
    assert!(!other.has_changed().unwrap());
    assert!(!agent.has_changed().unwrap());
    incoming.close();
    assert!(agent.has_changed().unwrap());
    assert!(other.has_changed().is_err());
}

#[test]
fn openings_share_a_reusable_limit_until_close() {
    let incoming = Openings::default();
    let slots: Vec<_> = (0..16).map(|_| incoming.slots.try_acquire().unwrap()).collect();
    assert!(incoming.slots.try_acquire().is_err());
    drop(slots);
    assert_eq!(incoming.slots.available_permits(), 16);
    incoming.close();
    assert!(incoming.slots.try_acquire().is_err());
}

#[tokio::test]
async fn closing_connection_releases_accepted_half_open_relay() {
    use tokio::io::AsyncWriteExt;
    let incoming = Openings::default();
    incoming.register("a", 9, "b", 10);
    let (_, _, route) = incoming.target("a", 9).unwrap();
    let (mut peer, stream) = tokio::io::duplex(16);
    let (local, mut other) = tokio::io::duplex(16);
    let slot = incoming.slots.clone().try_acquire_owned().unwrap();
    let task = exchange(route, incoming.agent.subscribe(), Arc::new(slot), Some(Duration::from_secs(10)), async { Ok(local) }, async { stream });
    tokio::pin!(task);
    peer.shutdown().await.unwrap();
    tokio::select! { biased; _ = &mut task => panic!(), _ = std::future::ready(()) => {} }
    incoming.remove("a", 9);
    tokio::select! { biased; _ = &mut task => panic!(), _ = std::future::ready(()) => {} }
    incoming.close();
    tokio::select! { biased; _ = &mut task => {}, _ = std::future::ready(()) => panic!("relay still running") }
    assert!(other.write_all(&[1]).await.is_err());
}

#[tokio::test]
async fn withdrawal_interrupts_accept_and_deadline_limits_open() {
    for expire in [false, true] {
        let incoming = Openings::default();
        incoming.register("a", 9, "b", 10);
        let (_, _, route) = incoming.target("a", 9).unwrap();
        let (local, _other) = tokio::io::duplex(16);
        let slot = incoming.slots.clone().try_acquire_owned().unwrap();
        let timeout = if expire { Duration::ZERO } else { Duration::from_secs(10) };
        let task = exchange(route, incoming.agent.subscribe(), Arc::new(slot), Some(timeout), async { Ok(local) }, std::future::pending::<tokio::io::DuplexStream>());
        tokio::pin!(task);
        tokio::select! { biased; _ = &mut task => panic!(), _ = std::future::ready(()) => {} }
        if !expire { incoming.remove("a", 9); }
        tokio::time::timeout(Duration::from_secs(1), task).await.unwrap();
        assert_eq!(incoming.slots.available_permits(), 16);
    }
}

#[cfg(windows)]
#[tokio::test]
async fn cancelled_agent_opens_hold_slots_until_blocking_work_returns() {
    let slots = Arc::new(Semaphore::new(2));
    let (release, wait) = crossbeam_channel::bounded(2);
    let (ready, mut entered) = tokio::sync::mpsc::unbounded_channel();
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let permit = Arc::new(slots.clone().try_acquire_owned().unwrap());
        let wait = wait.clone();
        let ready = ready.clone();
        tasks.push(tokio::spawn(blocking_open(permit, move || {
            ready.send(std::thread::current().id()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        })));
    }
    for task in tasks {
        assert_ne!(entered.recv().await.unwrap(), std::thread::current().id());
        task.abort();
        let _ = task.await;
    }
    assert_eq!(slots.available_permits(), 0);
    let (mut shell, mut peer) = tokio::io::duplex(16);
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    shell.write_u8(42).await.unwrap();
    assert_eq!(peer.read_u8().await.unwrap(), 42);
    for _ in 0..2 { release.send(()).unwrap(); }
    drop(tokio::time::timeout(Duration::from_secs(2), slots.acquire_many(2)).await.unwrap().unwrap());
}
