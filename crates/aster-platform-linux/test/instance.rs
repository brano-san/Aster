use super::*;
use std::sync::mpsc::channel;
use std::hash::{BuildHasher, RandomState};
use std::os::unix::fs::DirBuilderExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

struct SocketFixture {
    path: PathBuf,
    running: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl SocketFixture {
    fn new() -> Self {
        let nonce = RandomState::new().hash_one(std::process::id());
        let dir = std::env::temp_dir().join(format!("as-{nonce:016x}"));
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self { path: dir.join("s"), running: Arc::new(AtomicBool::new(true)), worker: None }
    }

    fn bind(&self, stage: &str) -> UnixListener {
        bind_listener(&self.path).unwrap_or_else(|error| {
            panic!("{stage} {} os={:?} {error}", self.path.display(), error.raw_os_error())
        })
    }
}

impl Drop for SocketFixture {
    fn drop(&mut self) {
        let mut failed = false;
        if let Some(worker) = self.worker.take() {
            self.running.store(false, Ordering::Release);
            let _ = UnixStream::connect(&self.path);
            failed = worker.join().is_err();
        }
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(lock_path(&self.path));
        let _ = std::fs::remove_dir(self.path.parent().unwrap());
        if !std::thread::panicking() { assert!(!failed, "listener panicked"); }
    }
}

#[test]
fn parallel_listener_fixtures_are_isolated_and_cleaned_up() {
    let first = SocketFixture::new();
    let second = SocketFixture::new();
    let path = first.path.clone();
    assert_ne!(path, second.path);
    let listener = first.bind("first");
    let other = second.bind("second");
    drop(listener);
    drop(first);
    assert!(!path.parent().unwrap().exists());
    assert!(UnixStream::connect(&second.path).is_ok());
    drop(other);
}

#[test]
fn inherited_lock_copy_does_not_delay_a_second_listener_probe() {
    let fixture = SocketFixture::new();
    let lock = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600)
        .open(lock_path(&fixture.path)).unwrap();
    let inherited = lock.try_clone().unwrap();
    let first = bind_with_lock(&fixture.path, lock, unsafe { libc::geteuid() }).unwrap();
    assert_eq!(bind_listener(&fixture.path).unwrap_err().kind(), io::ErrorKind::AddrInUse);
    drop(inherited);
    drop(first);
}

#[test]
fn the_first_listener_gets_messages_and_a_second_one_is_refused() {
    let mut fixture = SocketFixture::new();
    let running = fixture.running.clone();
    let (woke_tx, woke) = channel();
    let (query_tx, query_rx) = channel();
    let (rx, worker) = listen_on(fixture.bind("first listener"), Arc::new(move || {
        let _ = woke_tx.send(());
    }), Some(QuerySink { sender: query_tx, is_launch: |_| false }), move || running.load(Ordering::Acquire)).unwrap();
    fixture.worker = Some(worker);
    assert_eq!(bind_listener(&fixture.path).unwrap_err().kind(), io::ErrorKind::AddrInUse);
    let worker = std::thread::spawn(move || {
        let request = query_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        request.reply.send(Ok(request.request)).unwrap();
    });
    assert_eq!(query_at(&fixture.path, "pane list").unwrap(), "pane list");
    worker.join().unwrap();
    assert!(woke.recv_timeout(Duration::from_secs(5)).is_ok());
    for text in ["one", "two \u{442}\u{435}\u{441}\u{442}"] {
        use std::io::Write;
        UnixStream::connect(&fixture.path).unwrap().write_all(text.as_bytes()).unwrap();
        assert_eq!(rx.messages.recv_timeout(Duration::from_secs(5)).as_deref(), Ok(text));
        assert!(woke.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}

#[test]
fn instance_binding_preserves_non_socket_entries() {
    let fixture = SocketFixture::new();
    std::fs::File::create_new(&fixture.path).unwrap();
    assert!(bind_listener(&fixture.path).is_err());
    assert!(fixture.path.is_file());
}

#[test]
fn rejected_peer_receives_no_launch_data() {
    use std::io::Read;
    let (a, mut b) = UnixStream::pair().unwrap();
    assert!(query_stream(a, "payload", |_| Err(io::ErrorKind::PermissionDenied.into())).is_err());
    assert_eq!(b.read(&mut [0; 1]).unwrap(), 0);
}

#[test]
fn a_launch_is_not_delivered_until_the_instance_acknowledges_it() {
    use std::io::Read;
    let (mut a, mut b) = UnixStream::pair().unwrap();
    let peer = std::thread::spawn(move || {
        let mut frame = [0; 12];
        b.read_exact(&mut frame).unwrap();
        frame
    });
    assert!(wire::forward(&mut a, "payload").is_err());
    assert_eq!(&peer.join().unwrap()[5..], b"payload");
}

#[test]
fn an_existing_listener_cannot_be_replaced_during_startup() {
    let fixture = SocketFixture::new();
    let first = fixture.bind("initial bind");
    assert_eq!(bind_listener(&fixture.path).unwrap_err().kind(), io::ErrorKind::AddrInUse);
    drop(first);
    drop(fixture.bind("rebind after drop"));
}

#[test]
fn query_reply_applies_the_client_deadline() {
    use std::io::Write;
    let (mut client, mut peer) = UnixStream::pair().unwrap();
    peer.write_all(&[0]).unwrap();
    peer.write_all(&2u64.to_le_bytes()).unwrap();
    peer.write_all(b"ok").unwrap();
    assert_eq!(query_reply(&mut client, std::time::Instant::now, |s, left| s.set_read_timeout(Some(left))).unwrap(), "ok");
    let remaining = client.read_timeout().unwrap().unwrap();
    assert!(remaining <= wire::CLIENT_READ_TIMEOUT + Duration::from_secs(1));
}

#[test]
fn fragmented_query_reply_uses_one_deadline_for_all_reads() {
    use std::cell::{Cell, RefCell};
    use std::io::{Cursor, Read};
    use std::time::Instant;
    struct Fragmented(Cursor<Vec<u8>>);
    impl Read for Fragmented {
        fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
            let count = data.len().min(4);
            self.0.read(&mut data[..count])
        }
    }
    for step in [1, 12] {
        let start = Instant::now();
        let now = Cell::new(start);
        let timeouts = RefCell::new(Vec::new());
        let bytes = [vec![0], 5u64.to_le_bytes().to_vec(), b"hello".to_vec()].concat();
        let result = query_reply(Fragmented(Cursor::new(bytes)), || now.get(), |_, left| {
            timeouts.borrow_mut().push(left.as_secs());
            now.set(now.get() + Duration::from_secs(step));
            Ok(())
        });
        if step == 1 {
            assert_eq!(result.unwrap(), "hello");
            assert_eq!(timeouts.into_inner(), [35, 34, 33, 32, 31]);
        } else {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
            assert_eq!(timeouts.into_inner(), [35, 23, 11]);
        }
    }
}
