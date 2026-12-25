use super::*;
use std::net::TcpListener;
use std::time::Instant;

const WAIT: Duration = Duration::from_secs(5);

fn options() -> Options {
    Options { term: "xterm-256color".to_owned(), cols: 80, rows: 24, echo: true }
}

fn serve(protocol: Protocol) -> (Connection, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let connection = open(Address { protocol, host: "127.0.0.1".to_owned(), port }, options());
    let (server, _) = listener.accept().unwrap();
    server.set_read_timeout(Some(WAIT)).unwrap();
    (connection, server)
}

fn read_exact(server: &mut TcpStream, len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    server.read_exact(&mut buf).unwrap();
    buf
}

fn output_until(connection: &Connection, expected: &[u8]) -> Vec<u8> {
    let deadline = Instant::now() + WAIT;
    let mut seen = Vec::new();
    while !seen.windows(expected.len()).any(|w| w == expected) {
        let left = deadline.checked_duration_since(Instant::now()).unwrap_or_else(|| panic!("never saw {:?} in {:?}", String::from_utf8_lossy(expected), String::from_utf8_lossy(&seen)));
        match connection.output.recv_timeout(left) {
            Ok(bytes) => seen.extend(bytes),
            Err(_) => panic!("output ended before {:?}, got {:?}", String::from_utf8_lossy(expected), String::from_utf8_lossy(&seen)),
        }
    }
    seen
}

#[test]
fn telnet_negotiates_window_size_and_terminal_type() {
    let (connection, mut server) = serve(Protocol::Telnet);
    server.write_all(&[255, 253, 31]).unwrap();
    assert_eq!(read_exact(&mut server, 3), [255, 251, 31]);
    assert_eq!(read_exact(&mut server, 9), [255, 250, 31, 0, 80, 0, 24, 255, 240]);
    connection.input.send(Input::Resize(100, 30)).unwrap();
    assert_eq!(read_exact(&mut server, 9), [255, 250, 31, 0, 100, 0, 30, 255, 240]);
    server.write_all(&[255, 253, 24, 255, 250, 24, 1, 255, 240]).unwrap();
    assert_eq!(read_exact(&mut server, 3), [255, 251, 24]);
    let mut reply = vec![255, 250, 24, 0];
    reply.extend_from_slice(b"xterm-256color");
    reply.extend_from_slice(&[255, 240]);
    assert_eq!(read_exact(&mut server, reply.len()), reply);
}

#[test]
fn telnet_echoes_locally_until_the_server_echoes() {
    let (connection, mut server) = serve(Protocol::Telnet);
    connection.input.send(Input::Data(b"ab\r".to_vec())).unwrap();
    assert_eq!(read_exact(&mut server, 4), b"ab\r\n");
    output_until(&connection, b"ab\r\n");
    server.write_all(&[255, 251, 1]).unwrap();
    assert_eq!(read_exact(&mut server, 3), [255, 253, 1]);
    connection.input.send(Input::Data(vec![b'c', 255])).unwrap();
    assert_eq!(read_exact(&mut server, 3), [b'c', 255, 255]);
    server.write_all(b"remote").unwrap();
    let seen = output_until(&connection, b"remote");
    assert!(!seen.contains(&b'c'));
}

#[test]
fn telnet_data_reaches_the_terminal_without_commands() {
    let (connection, mut server) = serve(Protocol::Telnet);
    server.write_all(&[b'h', 255, 251, 3, b'i', 255, 255]).unwrap();
    assert_eq!(read_exact(&mut server, 3), [255, 253, 3]);
    let seen = output_until(&connection, &[b'i', 255]);
    assert_eq!(seen, [b'h', b'i', 255]);
}

#[test]
fn raw_tcp_echoes_and_sends_crlf() {
    let (connection, mut server) = serve(Protocol::Raw);
    server.write_all(b"hello\nworld\r\n").unwrap();
    output_until(&connection, b"hello\nworld\r\n");
    connection.input.send(Input::Data(b"x\r".to_vec())).unwrap();
    assert_eq!(read_exact(&mut server, 3), b"x\r\n");
    output_until(&connection, b"x\r\n");
    connection.input.send(Input::Data(vec![255])).unwrap();
    assert_eq!(read_exact(&mut server, 1), [255]);
}

#[test]
fn remote_close_ends_the_session_cleanly() {
    let (connection, server) = serve(Protocol::Telnet);
    drop(server);
    assert_eq!(connection.exit.recv_timeout(WAIT), Ok(0));
}

#[test]
fn closing_the_session_closes_the_socket() {
    let (connection, mut server) = serve(Protocol::Raw);
    connection.input.send(Input::Close).unwrap();
    assert_eq!(connection.exit.recv_timeout(WAIT), Ok(0));
    let mut buf = [0u8; 1];
    assert!(matches!(server.read(&mut buf), Ok(0) | Err(_)));
}

#[test]
fn refused_connection_reports_and_fails() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let connection = open(Address { protocol: Protocol::Telnet, host: "127.0.0.1".to_owned(), port }, options());
    assert_eq!(connection.exit.recv_timeout(Duration::from_secs(15)), Ok(1));
    let text: Vec<u8> = connection.output.try_iter().flatten().collect();
    assert!(String::from_utf8_lossy(&text).starts_with(&format!("Cannot connect to 127.0.0.1:{port}: ")));
}

#[test]
fn echo_can_be_left_to_the_stream_layer() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let connection = open(Address { protocol: Protocol::Raw, host: "127.0.0.1".to_owned(), port }, Options { echo: false, ..options() });
    let (mut server, _) = listener.accept().unwrap();
    server.set_read_timeout(Some(WAIT)).unwrap();
    connection.input.send(Input::Data(b"q\r".to_vec())).unwrap();
    assert_eq!(read_exact(&mut server, 3), b"q\r\n");
    server.write_all(b"done").unwrap();
    assert_eq!(output_until(&connection, b"done"), b"done");
}

#[test]
fn raw_input_skips_echo_and_newline_conversion() {
    let (connection, mut server) = serve(Protocol::Telnet);
    connection.input.send(Input::Raw(vec![b'\r', 0x18, 255, b'\n'])).unwrap();
    assert_eq!(read_exact(&mut server, 5), [b'\r', 0x18, 255, 255, b'\n']);
    let (connection, mut server) = serve(Protocol::Raw);
    connection.input.send(Input::Raw(b"a\rb".to_vec())).unwrap();
    assert_eq!(read_exact(&mut server, 3), b"a\rb");
    server.write_all(b"end").unwrap();
    assert_eq!(output_until(&connection, b"end"), b"end");
}

#[test]
fn failed_reader_start_does_not_confirm_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = Address { protocol: Protocol::Raw, host: "127.0.0.1".into(), port: listener.local_addr().unwrap().port() };
    let (ready, notifications) = bounded(1);
    let connection = open_with_reader(address, options(), str::to_owned, move || ready.send(()).unwrap(), |_| Err(std::io::Error::other("no reader")));
    let _peer = listener.accept().unwrap();
    assert_eq!(connection.exit.recv_timeout(WAIT), Ok(1));
    assert!(notifications.is_empty());
}

#[test]
fn close_interrupts_the_socket_without_waiting_for_the_writer() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (ready, entered) = bounded(1);
    let (resume, paused) = bounded(1);
    let connection = open_with(Address { protocol: Protocol::Raw, host: "127.0.0.1".into(), port }, options(), str::to_owned, move || {
        ready.send(()).unwrap();
        let _ = paused.recv();
    });
    let (mut server, _) = listener.accept().unwrap();
    entered.recv_timeout(WAIT).unwrap();
    server.set_read_timeout(Some(WAIT)).unwrap();
    connection.input.send(Input::Close).unwrap();
    let end = server.read(&mut [0]);
    resume.send(()).unwrap();
    assert_eq!(end.unwrap(), 0);
    assert_eq!(connection.exit.recv_timeout(WAIT), Ok(0));
}

#[test]
fn full_terminal_queue_does_not_prevent_shutdown() {
    for close in [true, false] {
        let (connection, mut peer) = serve(Protocol::Raw);
        let capacity = connection.output.capacity().expect("bounded terminal queue");
        for _ in 0..capacity {
            connection.input.send(Input::Data(vec![b'x'])).unwrap();
            assert_eq!(read_exact(&mut peer, 1), b"x");
        }
        assert!(connection.output.is_full());
        connection.input.send(Input::Data(vec![b'y'])).unwrap();
        peer.write_all(b"busy").unwrap();
        if close { connection.input.send(Input::Close).unwrap(); }
        drop(connection.input);
        assert_eq!(connection.exit.recv_timeout(WAIT), Ok(0));
    }
}

#[test]
fn resize_between_naws_negotiation_and_publication_sends_only_current_size() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    peer.set_read_timeout(Some(WAIT)).unwrap();
    let (writer, _) = listener.accept().unwrap();
    let (tx, input) = unbounded();
    let (publish, wire) = bounded(1);
    let (_live, alive) = bounded(0);
    let shared = Shared {
        protocol: Protocol::Telnet, telnet: Mutex::new(Telnet::new("aster", 80, 24).with_deferred_window()),
        remote_echo: AtomicBool::new(false), echo: false, output: unbounded().0,
        stop: Arc::default(), closing: AtomicBool::new(false), describe: str::to_owned,
    };
    let pending = shared.telnet.lock().unwrap().receive(&[255, 253, 31]);
    let worker = thread::spawn(move || write_loop(&mut &writer, &shared, &input, &wire, &alive));
    tx.send(Input::Resize(132, 43)).unwrap();
    tx.send(Input::Raw(vec![1])).unwrap();
    assert_eq!(read_exact(&mut peer, 1), [1]);
    for event in pending {
        if let TelnetEvent::Send(bytes) = event { publish.send(bytes).unwrap(); }
    }
    assert_eq!(read_exact(&mut peer, 12), [255, 251, 31, 255, 250, 31, 0, 132, 0, 43, 255, 240]);
    tx.send(Input::Close).unwrap();
    assert_eq!(worker.join().unwrap(), Some(0));
}

#[test]
fn transfer_receipt_follows_telnet_write_and_skips_cancelled_data() {
    let (connection, mut peer) = serve(Protocol::Telnet);
    let transfer = aster_proto::transfer_write::Transfer::new(1);
    let mut window = aster_proto::transfer_write::WriteWindow::default();
    let first = window.try_reserve(&transfer, 1).unwrap();
    transfer.cancel();
    connection.input.send(Input::Transfer(vec![1], first)).unwrap();
    let next = window.try_reserve(&aster_proto::transfer_write::Transfer::new(2), 2).unwrap();
    let start = Instant::now();
    connection.input.send(Input::Transfer(vec![10, 255], next)).unwrap();
    assert_eq!(window.recv_timeout(WAIT).unwrap().outcome, Err(ErrorKind::Interrupted));
    assert!(window.recv_timeout(WAIT).unwrap().outcome.unwrap() >= start);
    assert_eq!(read_exact(&mut peer, 3), [10, 255, 255]);
}

#[test]
fn processed_input_reaches_wire_once() {
    use aster_proto::stream::{Outgoing, StreamOptions};
    for protocol in [Protocol::Raw, Protocol::Telnet] {
        let (connection, mut peer) = serve(protocol);
        let mut hex = Outgoing::new(&StreamOptions { input: InputMode::ReadlineHex, ..Default::default() });
        let mut text = Outgoing::new(&StreamOptions { newlines_out: Newlines::Lf, ..Default::default() });
        let binary = hex.feed(b"41 0a 42 0d ff\r").send;
        let line = text.feed(b"end\r").send;
        assert_eq!(binary, [65, 10, 66, 13, 255]);
        assert_eq!(line, b"end\n");
        connection.input.send(Input::Processed(binary)).unwrap();
        connection.input.send(Input::Processed(line)).unwrap();
        connection.input.send(Input::Data(b"key\r".to_vec())).unwrap();
        let mut expected = vec![65, 10, 66, 13, 255];
        if protocol == Protocol::Telnet { expected.push(255); }
        expected.extend_from_slice(b"end\nkey\r\n");
        assert_eq!(read_exact(&mut peer, expected.len()), expected);
        output_until(&connection, b"end");
    }
}

#[test]
fn processed_bytes_break_pending_crlf_pair() {
    for protocol in [Protocol::Raw, Protocol::Telnet] {
        let (connection, mut peer) = serve(protocol);
        let send = |input| connection.input.send(input).unwrap();
        let transfer = aster_proto::transfer_write::Transfer::new(1);
        let mut window = aster_proto::transfer_write::WriteWindow::default();
        for block in [Input::Processed(vec![88]), Input::Raw(vec![88]), Input::Transfer(vec![88], window.try_reserve(&transfer, 1).unwrap())] {
            send(Input::Data(vec![13]));
            send(block);
            send(Input::Data(vec![10, 65, 66]));
            assert_eq!(read_exact(&mut peer, 6), b"\r\nX\r\nA");
            assert_eq!(read_exact(&mut peer, 1), b"B");
        }
        send(Input::Data(vec![13]));
        send(Input::Processed(vec![]));
        send(Input::Raw(vec![]));
        send(Input::Resize(91, 24));
        let cancelled = window.try_reserve(&transfer, 1).unwrap();
        transfer.cancel();
        send(Input::Transfer(vec![88], cancelled));
        send(Input::Data(vec![10, 65]));
        assert_eq!(read_exact(&mut peer, 3), b"\r\nA");
    }
}

#[test]
fn acknowledged_input_preserves_modes_and_echo() {
    for protocol in [Protocol::Raw, Protocol::Telnet] {
        for mode in [TransferMode::Data, TransferMode::Processed, TransferMode::Raw] {
            let (connection, mut peer) = serve(protocol);
            let block = vec![65, 13, 66, 255];
            let tx = aster_proto::transfer_write::Transfer::new(1);
            let mut window = aster_proto::transfer_write::WriteWindow::default();
            let receipt = window.try_reserve(&tx, 1).unwrap();
            tx.cancel();
            connection.input.send(Input::Write(mode, vec![88], receipt)).unwrap();
            assert_eq!(window.recv_timeout(WAIT).unwrap().outcome, Err(ErrorKind::Interrupted));
            let receipt = window.try_reserve(&aster_proto::transfer_write::Transfer::new(2), 4).unwrap();
            connection.input.send(Input::Write(mode, block.clone(), receipt)).unwrap();
            window.recv_timeout(WAIT).unwrap().outcome.unwrap();
            let mut expected = block;
            if mode == TransferMode::Data { expected.insert(2, 10); }
            if protocol == Protocol::Telnet { expected.push(255); }
            assert_eq!(read_exact(&mut peer, expected.len()), expected);
            connection.input.send(Input::Data(b"marker".to_vec())).unwrap();
            let shown = output_until(&connection, b"marker");
            assert!(!shown.contains(&88));
            assert_eq!(shown.contains(&65), mode != TransferMode::Raw);
        }
    }
}

#[test]
fn network_receipt_waits_for_last_write() {
    struct Gate(Sender<()>, Receiver<()>, bool);
    impl Write for Gate {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.send(()).unwrap();
            self.1.recv_timeout(WAIT).unwrap();
            if self.2 { return Err(ErrorKind::BrokenPipe.into()); }
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    for failure in [false, true] {
        let (entered, wait) = bounded(1);
        let (release, resume) = bounded(1);
        let (tx, input) = unbounded();
        let (_publish, wire) = bounded(1);
        let (_live, alive) = bounded(0);
        let (output, _read) = unbounded();
        let shared = Shared {
            protocol: Protocol::Raw, telnet: Mutex::new(Telnet::new("aster", 80, 24)),
            remote_echo: AtomicBool::new(false), echo: false, output,
            stop: Arc::default(), closing: AtomicBool::new(false), describe: str::to_owned,
        };
        let worker = thread::spawn(move || write_loop(&mut Gate(entered, resume, failure), &shared, &input, &wire, &alive));
        let mut window = aster_proto::transfer_write::WriteWindow::default();
        let receipt = window.try_reserve(&aster_proto::transfer_write::Transfer::new(1), 1).unwrap();
        tx.send(Input::Transfer(vec![65], receipt)).unwrap();
        wait.recv_timeout(WAIT).unwrap();
        assert!(matches!(window.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        let queued = aster_proto::transfer_write::Transfer::new(2);
        let remaining = aster_proto::transfer_write::MAX_BYTES - 1;
        let ticket = window.try_reserve(&queued, remaining).unwrap();
        tx.send(Input::Transfer(vec![0; remaining], ticket)).unwrap();
        assert_eq!(window.try_reserve(&queued, 1), Err(std::io::ErrorKind::WouldBlock));
        queued.cancel();
        let start = Instant::now();
        release.send(()).unwrap();
        let outcome = window.recv_timeout(WAIT).unwrap().outcome;
        let discarded = window.recv_timeout(WAIT).unwrap();
        assert_eq!(discarded.id, 2);
        assert!(discarded.outcome.is_err());
        window.try_reserve(&aster_proto::transfer_write::Transfer::new(3), aster_proto::transfer_write::MAX_BYTES).unwrap();
        if failure { assert_eq!(outcome, Err(ErrorKind::BrokenPipe)); }
        else { assert!(outcome.unwrap() >= start); tx.send(Input::Close).unwrap(); }
        assert_eq!(worker.join().unwrap(), Some(u32::from(failure)));
    }
}
