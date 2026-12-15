use super::*;
use std::time::Duration;

#[test]
fn the_first_listener_gets_messages_and_a_second_one_is_refused() {
    std::env::set_var("ASTER_INSTANCE", format!("aster-test-{}", std::process::id()));
    let (woke_tx, woke) = channel();
    let (query_tx, query_rx) = channel();
    let rx = listen_queries(Arc::new(move || {
        let _ = woke_tx.send(());
    }), QuerySink { sender: query_tx, is_launch: |_| false })
    .expect("first listener");
    assert!(listen(Arc::new(|| {})).is_none(), "only one instance listens");
    let worker = std::thread::spawn(move || {
        let request = query_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        request.reply.send(Ok(request.request)).unwrap();
    });
    assert_eq!(query("pane list").unwrap(), "pane list");
    worker.join().unwrap();
    assert!(woke.recv_timeout(Duration::from_secs(5)).is_ok());
    for text in ["one", "two \u{442}\u{435}\u{441}\u{442}"] {
        assert!(send(text));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).as_deref(), Ok(text));
        assert!(woke.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}

#[test]
fn instance_binding_preserves_non_socket_entries() {
    let path = std::env::temp_dir().join(format!("aster-regular-{}", std::process::id()));
    std::fs::File::create_new(&path).unwrap();
    assert!(bind_listener(&path).is_err());
    assert!(path.is_file());
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_file(lock_path(&path)).unwrap();
}

#[test]
fn rejected_peer_receives_no_launch_data() {
    use std::io::Read;
    let (a, mut b) = UnixStream::pair().unwrap();
    assert!(deliver(a, "payload", |_| Err(io::ErrorKind::PermissionDenied.into())).is_err());
    assert_eq!(b.read(&mut [0; 1]).unwrap(), 0);
}

#[test]
fn a_launch_is_not_delivered_until_the_instance_acknowledges_it() {
    use std::io::Read;
    let (a, mut b) = UnixStream::pair().unwrap();
    let peer = std::thread::spawn(move || {
        let mut frame = [0; 12];
        b.read_exact(&mut frame).unwrap();
        frame
    });
    assert!(deliver(a, "payload", |_| Ok(())).is_err());
    assert_eq!(&peer.join().unwrap()[5..], b"payload");
}

#[test]
fn an_existing_listener_cannot_be_replaced_during_startup() {
    let path = std::env::temp_dir().join(format!("aster-election-{}", std::process::id()));
    let first = bind_listener(&path).unwrap();
    assert!(bind_listener(&path).is_err());
    drop(first);
    let next = bind_listener(&path).unwrap();
    drop(next);
    std::fs::remove_file(path.clone()).unwrap();
    std::fs::remove_file(lock_path(&path)).unwrap();
}

#[test]
fn query_reply_applies_the_client_deadline() {
    use std::io::Write;
    let (mut client, mut peer) = UnixStream::pair().unwrap();
    peer.write_all(&[0]).unwrap();
    peer.write_all(&2u64.to_le_bytes()).unwrap();
    peer.write_all(b"ok").unwrap();
    assert_eq!(query_reply(&mut client).unwrap(), "ok");
    let remaining = client.read_timeout().unwrap().unwrap();
    assert!(remaining <= wire::CLIENT_READ_TIMEOUT + Duration::from_secs(1));
}
