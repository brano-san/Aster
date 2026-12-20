use super::*;
use std::sync::mpsc::Sender;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

fn request() -> SpawnRequest {
    SpawnRequest {
        system_console: false,
        command: "shell".into(),
        args: vec!["-l".into(), "two words".into()],
        cwd: Some(PathBuf::from("/srv/app")),
        env: vec![("TERM".into(), "xterm-256color".into()), ("EMPTY".into(), String::new())],
        local_environment: Some(Box::new(aster_core::environment::LocalEnvironment {
            refresh: true, set_comspec: true, disable_shell_integration: true, global: [("A".into(), "$HOME".into())].into(), profile: [("A".into(), "$A/bin".into())].into(),
        })),
        cols: 120,
        rows: 40,
    }
}

#[derive(Clone, Default)]
struct Seen {
    protected: Arc<AtomicBool>,
    sizes: Arc<Mutex<Vec<(u16, u16)>>>,
    killed: Arc<AtomicBool>,
}

struct FakePty(Seen, Arc<Mutex<Option<std::sync::mpsc::Sender<u32>>>>, std::io::PipeWriter);

impl Pty for FakePty {
    fn protected_writer(&self) -> Option<crate::ProtectedWriter> {
        let seen = self.0.protected.clone();
        let input = self.2.try_clone().unwrap();
        Some(Box::new(move |bytes| {
            seen.store(true, Ordering::SeqCst);
            (&input).write_all(&bytes)
        }))
    }

    fn resize(&self, cols: u16, rows: u16) {
        self.0.sizes.lock().unwrap().push((cols, rows));
    }

    fn kill(&self) {
        self.0.killed.store(true, Ordering::SeqCst);
        if let Some(tx) = self.1.lock().unwrap().take() {
            let _ = tx.send(9);
        }
    }

    fn pid(&self) -> u32 {
        4242
    }
}

fn fake_shell(seen: Seen) -> Spawned {
    let (in_read, in_write) = std::io::pipe().unwrap();
    let (out_read, mut out_write) = std::io::pipe().unwrap();
    let (exit_tx, exit_rx) = channel();
    let exit = Arc::new(Mutex::new(Some(exit_tx)));
    let ender = exit.clone();
    std::thread::spawn(move || {
        let mut input = in_read;
        let mut buf = [0u8; 256];
        while let Ok(n) = input.read(&mut buf) {
            if n == 0 {
                break;
            }
            let text = String::from_utf8_lossy(&buf[..n]).into_owned();
            if text.trim() == "exit" {
                if let Some(tx) = ender.lock().unwrap().take() {
                    let _ = tx.send(3);
                }
                break;
            }
            if out_write.write_all(format!("echo:{text}").as_bytes()).is_err() {
                break;
            }
        }
    });
    Spawned { pty: Box::new(FakePty(seen, exit, in_write.try_clone().unwrap())), reader: Box::new(out_read), writer: Box::new(in_write), raw: None, wait: Box::new(move || exit_rx.recv().ok()) }
}

fn connected(token_host: &'static str, token_client: &str, seen: Seen, spawn_fails: bool) -> Result<Spawned, PlatformError> {
    let (to_host_read, to_host_write) = std::io::pipe().unwrap();
    let (to_client_read, to_client_write) = std::io::pipe().unwrap();
    std::thread::spawn(move || {
        let spawn = move |req: &SpawnRequest| {
            assert_eq!(req, &request());
            if spawn_fails {
                Err(PlatformError::new(2, "no such shell"))
            } else {
                Ok(fake_shell(seen.clone()))
            }
        };
        let _ = serve(Box::new(to_host_read), Box::new(to_client_write), token_host, &spawn);
    });
    client(Box::new(to_client_read), Box::new(to_host_write), token_client, &request())
}

fn read_some(r: &mut dyn Read, want: &str) -> String {
    let mut seen = String::new();
    let mut buf = [0u8; 256];
    while !seen.contains(want) {
        let n = r.read(&mut buf).unwrap();
        assert!(n > 0, "closed before {want:?}: {seen:?}");
        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    seen
}

#[test]
fn spawn_requests_survive_encoding() {
    assert_eq!(decode_request(&encode_request(&request())), Some(request()));
    let mut bare = request();
    bare.cwd = None;
    bare.system_console = true;
    bare.env.clear();
    assert_eq!(decode_request(&encode_request(&bare)), Some(bare));
    assert_eq!(decode_request(&[1, 2, 3]), None);
}

#[test]
fn host_frame_consumes_exactly_one_message() {
    let mut bytes = Vec::new();
    write_frame(&mut bytes, DATA, b"\0\xffpayload").unwrap();
    let boundary = bytes.len();
    write_frame(&mut bytes, EXIT, &[]).unwrap();
    for split in 0..=bytes.len() {
        let mut reader = bytes[..split].chain(&bytes[split..]);
        assert_eq!(read_frame(&mut reader).unwrap(), Some((DATA, b"\0\xffpayload".to_vec())));
        let (head, tail) = reader.into_inner();
        assert_eq!([head, tail].concat(), &bytes[boundary..]);
        let mut remaining = head.chain(tail);
        assert_eq!(read_frame(&mut remaining).unwrap(), Some((EXIT, vec![])));
        assert_eq!(read_frame(&mut remaining).unwrap(), None);
    }
    for end in 1..boundary {
        assert_eq!(read_frame(&mut &bytes[..end]).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    }
}

#[test]
fn frames_round_trip_and_oversized_ones_are_refused() {
    let mut buf = Vec::new();
    write_frame(&mut buf, DATA, b"hello").unwrap();
    write_frame(&mut buf, KILL, &[]).unwrap();
    let mut r: &[u8] = &buf;
    assert_eq!(read_frame(&mut r).unwrap(), Some((DATA, b"hello".to_vec())));
    assert_eq!(read_frame(&mut r).unwrap(), Some((KILL, Vec::new())));
    assert_eq!(read_frame(&mut r).unwrap(), None);
    let huge = [DATA, 0xff, 0xff, 0xff, 0x7f];
    assert!(read_frame(&mut &huge[..]).is_err());
}

#[test]
fn a_hosted_shell_echoes_resizes_and_reports_its_exit_code() {
    let seen = Seen::default();
    let Spawned { pty, mut reader, mut writer, wait, .. } = connected("t0ken", "t0ken", seen.clone(), false).unwrap();
    assert_eq!(pty.pid(), 4242);
    writer.write_all(b"ls").unwrap();
    assert!(read_some(&mut *reader, "echo:ls").contains("echo:ls"));
    pty.resize(100, 30);
    writer.write_all(b"pwd").unwrap();
    read_some(&mut *reader, "echo:pwd");
    assert_eq!(seen.sizes.lock().unwrap().as_slice(), [(100, 30)]);
    writer.write_all(b"exit").unwrap();
    assert_eq!(wait(), Some(3));
    let mut rest = Vec::new();
    assert!(reader.read_to_end(&mut rest).is_ok(), "output closes after the exit");
}

#[test]
fn killing_through_the_host_stops_the_shell() {
    let seen = Seen::default();
    let spawned = connected("k", "k", seen.clone(), false).unwrap();
    spawned.pty.kill();
    assert_eq!((spawned.wait)(), Some(9));
    assert!(seen.killed.load(Ordering::SeqCst));
}

#[test]
fn a_wrong_token_or_a_failed_spawn_is_reported_to_the_client() {
    let wrong = connected("right", "wrong", Seen::default(), false);
    assert!(wrong.is_err());
    let failed = connected("t", "t", Seen::default(), true);
    assert_eq!(failed.err().map(|e| e.message), Some("no such shell".to_owned()));
}

#[test]
fn closing_the_client_kills_the_hosted_shell() {
    let seen = Seen::default();
    let spawned = connected("c", "c", seen.clone(), false).unwrap();
    drop(spawned);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !seen.killed.load(Ordering::SeqCst) {
        assert!(std::time::Instant::now() < deadline, "the host never killed the shell");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn persistent_connection(host: Arc<persistent::Host>, seen: Seen, token: &str) -> (io::Result<persistent::Client>, std::thread::JoinHandle<io::Result<()>>) {
    let (host_read, client_write) = io::pipe().unwrap();
    let (client_read, host_write) = io::pipe().unwrap();
    let worker = std::thread::spawn(move || host.serve(persistent::Connection::new(Box::new(host_read), Box::new(host_write), || Ok(())), "token", &|req, options| {
        assert_eq!(req, &request());
        assert_eq!(options, "options");
        Ok(fake_shell(seen.clone()))
    }));
    (persistent::Client::connect(persistent::Connection::new(Box::new(client_read), Box::new(client_write), || Ok(())), token), worker)
}

#[test]
fn persistent_connections_replay_output_and_keep_sessions_independent() {
    let host = Arc::new(persistent::Host::new(100));
    let seen = Seen::default();
    let (client, _) = persistent_connection(host.clone(), seen.clone(), "wrong token");
    assert!(client.is_err());
    let (client, first_connection) = persistent_connection(host.clone(), seen.clone(), "token");
    let mut client = client.unwrap();
    let first = client.spawn_profile(&request(), "Shell 🌿", "options", Some("shell-id")).unwrap();
    let second = client.spawn(&request(), "Other shell", "options").unwrap();
    assert_ne!(first, second);
    let (spawned, replay) = client.attach(first).unwrap();
    assert!(replay.is_empty());
    let Spawned { pty, mut reader, mut writer, wait, .. } = spawned;
    assert_eq!(pty.host_session_id(), Some(first));
    pty.resize(90, 25);
    writer.write_all(b"history").unwrap();
    read_some(&mut *reader, "echo:history");
    pty.protected_writer().unwrap()(b"test-value".to_vec()).unwrap();
    read_some(&mut *reader, "echo:test-value");
    assert!(seen.protected.load(Ordering::SeqCst));
    writer.write_all(b"\r\n\x1b]133;A\x07").unwrap();
    read_some(&mut *reader, "\x1b]133;A\x07");
    pty.detach();
    first_connection.join().unwrap().unwrap();
    assert_eq!(wait(), None);
    assert!(!seen.killed.load(Ordering::SeqCst));

    let (client, _) = persistent_connection(host.clone(), seen.clone(), "token");
    let mut client = client.unwrap();
    let mut list = client.list().unwrap();
    list.sort_by_key(|entry| entry.id);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0], persistent::SessionInfo { id: first, pid: 4242, profile_id: Some("shell-id".into()), title: "Shell 🌿".into(), cwd: "/srv/app".into(), cols: 90, rows: 25 });
    client.kill(second).unwrap();
    assert!(seen.killed.load(Ordering::SeqCst));
    assert_eq!(client.list().unwrap(), [list.remove(0)]);
    let (mut spawned, replay) = client.attach(first).unwrap();
    assert_eq!(replay, b"echo:history<secret>");
    let (observer, _) = persistent_connection(host.clone(), seen.clone(), "token");
    observer.unwrap().kill_detached(first).unwrap();
    spawned.pty.force_resize(90, 25);
    spawned.writer.write_all(b"live").unwrap();
    assert_eq!(read_some(&mut *spawned.reader, "echo:live"), "echo:live");
    assert_eq!(seen.sizes.lock().unwrap().as_slice(), [(90, 25), (89, 25), (90, 25)]);
    spawned.writer.write_all(b"exit").unwrap();
    assert_eq!((spawned.wait)(), Some(3));
    let (client, _) = persistent_connection(host, seen, "token");
    assert!(client.unwrap().list().unwrap().is_empty());
}

#[test]
fn resize_uses_a_worker_and_preserves_input_errors() {
    struct Transport(std::sync::mpsc::Sender<std::thread::ThreadId>);
    impl Write for Transport {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            match bytes[0] {
                RESIZE => self.0.send(std::thread::current().id()).unwrap(),
                DATA => return Err(io::ErrorKind::ConnectionReset.into()),
                _ => {}
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }
    let mut replies = Vec::new();
    write_frame(&mut replies, READY, &42u32.to_le_bytes()).unwrap();
    let (tx, rx) = channel();
    let mut spawned = client(Box::new(io::Cursor::new(replies)), Box::new(Transport(tx)), "test", &request()).unwrap();
    spawned.pty.resize(132, 44);
    assert_ne!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), std::thread::current().id());
    assert_eq!(spawned.writer.write_all(b"input").unwrap_err().kind(), io::ErrorKind::ConnectionReset);
}

#[test]
fn failed_ready_reply_terminates_the_spawned_process() {
    let mut input = Vec::new();
    write_frame(&mut input, HELLO, b"token").unwrap();
    write_frame(&mut input, SPAWN, &encode_request(&request())).unwrap();
    let seen = Seen::default();
    let (reader, writer) = io::pipe().unwrap();
    drop(reader);
    let result = serve(Box::new(io::Cursor::new(input)), Box::new(writer), "token", &|_| Ok(fake_shell(seen.clone())));
    assert!(result.is_err());
    assert!(seen.killed.load(Ordering::SeqCst));
}

#[test]
fn blocked_host_input_allows_kill_and_disconnect() {
    struct Child(Sender<()>);
    impl Pty for Child {
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) { self.0.send(()).unwrap(); }
        fn pid(&self) -> u32 { 4 }
    }
    struct Block(Sender<()>, Receiver<()>);
    impl Write for Block {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0.send(()).unwrap();
            self.1.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }
    for kill in [false, true] {
        let (reader, mut client) = io::pipe().unwrap();
        let (entered, pending) = channel();
        let (stop, release) = channel();
        let (done, ended) = channel();
        let worker = std::thread::spawn(move || {
            let child = Mutex::new(Some(Spawned { pty: Box::new(Child(stop)), reader: Box::new(io::empty()),
                writer: Box::new(Block(entered, release)), raw: None, wait: Box::new(|| Some(0)) }));
            let result = serve(Box::new(reader), Box::new(io::sink()), "token", &|_| Ok(child.lock().unwrap().take().unwrap()));
            done.send(result).unwrap();
        });
        write_frame(&mut client, HELLO, b"token").unwrap();
        write_frame(&mut client, SPAWN, &encode_request(&request())).unwrap();
        write_frame(&mut client, DATA, b"input").unwrap();
        pending.recv_timeout(Duration::from_secs(5)).unwrap();
        if kill { write_frame(&mut client, KILL, &[]).unwrap(); } else { drop(client); }
        ended.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
        worker.join().unwrap();
    }
}

thread_local! {
    pub static PACK_ALLOCATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Counted<'a> {
    stream: &'a [u8],
    reads: usize,
}

impl Read for Counted<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.reads += 1;
        self.stream.read(out)
    }
}

#[test]
fn streaming_host_frames_count_reads_and_reuse_packing() {
    for chunk in [64usize, 4096, 65536] {
        let count = (64 << 20) / chunk;
        let mut wire = Vec::with_capacity(count * (6 + chunk));
        let data = vec![b'x'; chunk];
        PACK_ALLOCATIONS.set(0);
        let mut writer = FrameWriter::new(&mut wire);
        for _ in 0..count {
            writer.send(DATA, &data).unwrap();
        }
        let mut input = streaming_reader(Counted { stream: &wire, reads: 0 });
        for _ in 0..count {
            let (kind, bytes) = read_frame(&mut input).unwrap().unwrap();
            assert_eq!(kind, DATA);
            assert_eq!(bytes, data);
        }
        eprintln!("host chunk={chunk} frames={count} reads={} packs={}", input.get_ref().reads, PACK_ALLOCATIONS.get());
        assert!(input.get_ref().reads <= count * 2);
        assert_eq!(PACK_ALLOCATIONS.get(), 1);
    }
}

#[test]
fn large_and_control_frames_leave_the_stream_buffer_bounded() {
    let mut writer = FrameWriter::new(Vec::new());
    for bytes in [&b"input"[..], &[0; 65536][..], &[1; 65537][..]] {
        writer.send(DATA, bytes).unwrap();
    }
    let size = writer.frame.capacity();
    assert!(size <= 65542);
    writer.send(READY, &[2; 131072]).unwrap();
    assert_eq!(writer.frame.capacity(), size);
    let mut partial = writer.output.as_slice();
    let mut reader = streaming_reader((&mut partial).take(4));
    assert_eq!(read_frame(&mut reader).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    let mut input = streaming_reader(writer.output.as_slice());
    for expected in [5, 65536, 65537, 131072] {
        assert_eq!(read_frame(&mut input).unwrap().unwrap().1.len(), expected);
    }
    assert!(read_frame(&mut input).unwrap().is_none());
}

#[test]
fn host_empty_read_does_not_consume_or_wait() {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut output = Output { rx, cursor: Default::default() };
    tx.send(b"ab".to_vec()).unwrap();
    assert_eq!(output.read(&mut []).unwrap(), 0);
    assert!(matches!(tx.try_send(vec![]), Err(std::sync::mpsc::TrySendError::Full(_))));
    let mut first = [0];
    output.read_exact(&mut first).unwrap();
    assert_eq!(first, *b"a");
    tx.send(vec![]).unwrap();
    drop(tx);
    let mut rest = Vec::new();
    output.read_to_end(&mut rest).unwrap();
    assert_eq!(rest, b"b");
}

#[test]
fn raw_frames_reuse_the_data_buffer_and_skip_protected_input() {
    use persistent::{RAW_DATA, PROTECTED_INPUT};
    let mut counts = Vec::new();
    for kinds in [[DATA, DATA], [RAW_DATA, RAW_DATA], [DATA, RAW_DATA]] {
        PACK_ALLOCATIONS.set(0);
        let mut writer = FrameWriter::new(io::sink());
        for i in 0..65536 { writer.send(kinds[i % 2], &[1; 1024]).unwrap(); }
        counts.push(PACK_ALLOCATIONS.get());
        writer.send(PROTECTED_INPUT, b"secret").unwrap();
        assert_ne!(writer.frame.last(), Some(&b't'));
        writer.send(RAW_DATA, &[0; 65537]).unwrap();
        assert!(writer.frame.capacity() <= 65542);
    }
    eprintln!("packs_64MiB_data_raw_mixed={counts:?}");
    assert_eq!(counts, [1, 1, 1]);
}

#[test]
fn host_clients_reject_malformed_status_frames() {
    for len in [0, 3, 4, 5] {
        let mut wire = Vec::new();
        write_frame(&mut wire, READY, &vec![1; len]).unwrap();
        let mut ready = false;
        let result = client_with_ready(Box::new(io::Cursor::new(wire)), Box::new(io::sink()), "token", &request(), || ready = true);
        assert_eq!((result.is_ok(), ready), (len == 4, len == 4));
        for kind in [EXIT, RESIZE] {
            let mut wire = Vec::new();
            write_frame(&mut wire, READY, &1u32.to_le_bytes()).unwrap();
            write_frame(&mut wire, kind, &vec![1; len]).unwrap();
            write_frame(&mut wire, EXIT, &42u32.to_le_bytes()).unwrap();
            let remote = client(Box::new(io::Cursor::new(wire)), Box::new(io::sink()), "token", &request()).unwrap();
            assert_eq!((remote.wait)().is_some(), kind == EXIT && len == 4);
        }
    }
}

#[test]
fn long_cluster_keeps_host_writer_alive() {
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }
    let text = format!("\x1b[200~a{}\x1b[201~", "\u{301}".repeat(8_388_608));
    let mut expected = text.as_bytes().to_vec();
    expected.push(b'z');
    for mode in 0..3 {
        let (reader, mut reply) = io::pipe().unwrap();
        let capture = Capture::default();
        let mut spawned = if mode == 0 {
            write_frame(&mut reply, READY, &1u32.to_le_bytes()).unwrap();
            client(Box::new(reader), Box::new(capture.clone()), "token", &request()).unwrap()
        } else {
            write_frame(&mut reply, READY, &[]).unwrap();
            write_frame(&mut reply, READY, &1u32.to_le_bytes()).unwrap();
            write_frame(&mut reply, 12, &[]).unwrap();
            let connection = persistent::Connection::new(Box::new(reader), Box::new(capture.clone()), || Ok(()));
            let (spawned, _) = persistent::Client::connect(connection, "token").unwrap().attach(1).unwrap();
            spawned
        };
        let writer = if mode == 2 { spawned.raw.as_mut().unwrap() } else { &mut spawned.writer };
        capture.0.lock().unwrap().clear();
        writer.write_all(text.as_bytes()).unwrap();
        writer.write_all(b"z").unwrap();
        let wire = capture.0.lock().unwrap();
        let mut frames = &wire[..];
        let mut offset = 0;
        while let Some((kind, data)) = read_frame(&mut frames).unwrap() {
            assert_eq!(kind, if mode == 2 { persistent::RAW_DATA } else { DATA });
            assert!(data.len() <= 65536);
            assert_eq!(data, &expected[offset..offset+data.len()]);
            offset += data.len();
        }
        assert_eq!(offset, expected.len());
    }
}

#[test]
fn queued_small_output_coalesces() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut output = Output { rx, cursor: Default::default() };
    let expected: Vec<u8> = "λ🦀\x1b[34m".as_bytes().iter().copied().cycle().take(2048).collect();
    for bytes in expected.chunks(32) { tx.send(bytes.to_vec()).unwrap(); }
    drop(tx);
    let mut data = Vec::new();
    let mut buf = Vec::new();
    let mut reads = 0;
    loop {
        let n = read_output(&mut output, &mut buf).unwrap();
        if n == 0 { break; }
        data.extend_from_slice(&buf[..n]);
        reads += 1;
    }
    assert_eq!(data, expected);
    eprintln!("queued_from=host messages=64 bytes={} deliveries={reads}", data.len());
    assert_eq!(reads, 1);
}

#[cfg(windows)]
#[test]
fn unrepresentable_cwd_is_rejected_before_both_spawn_frames() {
    use std::os::windows::ffi::OsStringExt;
    let mut req = request();
    req.cwd = Some(std::ffi::OsString::from_wide(&[0xd813]).into());
    let (mut sent, output) = io::pipe().unwrap();
    assert!(client(Box::new(io::empty()), Box::new(output), "token", &req).is_err());
    assert!(read_frame(&mut sent).unwrap().is_none());
    let mut reply = Vec::new();
    write_frame(&mut reply, READY, &[]).unwrap();
    let (mut sent, output) = io::pipe().unwrap();
    let connection = persistent::Connection::new(Box::new(io::Cursor::new(reply)), Box::new(output), || Ok(()));
    let mut client = persistent::Client::connect(connection, "token").unwrap();
    assert_eq!(client.spawn(&req, "", "").unwrap_err().kind(), io::ErrorKind::InvalidInput);
    drop(client);
    assert_eq!(read_frame(&mut sent).unwrap().unwrap().0, HELLO);
    assert!(read_frame(&mut sent).unwrap().is_none());
}
