use super::*;
use crossbeam_channel::{unbounded, Receiver, Sender};
use aster_core::profile::{InputMode, LoginStep};
use aster_platform::Pty;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(5);

struct Nothing;

impl Pty for Nothing {
    fn resize(&self, _cols: u16, _rows: u16) {}

    fn kill(&self) {}

    fn pid(&self) -> u32 {
        0
    }
}

struct Tap(Sender<Vec<u8>>);

impl Write for Tap {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = self.0.send(buf.to_vec());
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Feed(Receiver<Vec<u8>>);

impl Read for Feed {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self.0.recv() {
            Ok(bytes) => {
                out[..bytes.len()].copy_from_slice(&bytes);
                Ok(bytes.len())
            }
            Err(_) => Ok(0),
        }
    }
}

struct Fake {
    spawned: Spawned,
    output: Sender<Vec<u8>>,
    keys: Receiver<Vec<u8>>,
    raw: Receiver<Vec<u8>>,
}

fn fake() -> Fake {
    let (output, from_session) = unbounded();
    let (keys_tx, keys) = unbounded();
    let (raw_tx, raw) = unbounded();
    let spawned = Spawned {
        pty: Box::new(Nothing),
        reader: Box::new(Feed(from_session)),
        writer: Box::new(Tap(keys_tx)),
        raw: Some(Box::new(Tap(raw_tx))),
        wait: Box::new(|| Some(0)),
    };
    Fake { spawned, output, keys, raw }
}

fn line_mode() -> Stream {
    Stream { input: Some(InputMode::Line), login: Some(vec![LoginStep { expect: "login:".into(), send: r"admin\r".into(), ..LoginStep::default() }]), ..Stream::default() }
}

#[test]
fn plain_profiles_are_not_wrapped() {
    let fake = fake();
    let mut spawned = wrap(fake.spawned, Some(&Stream::default()));
    spawned.writer.write_all(b"x").unwrap();
    assert_eq!(fake.keys.recv_timeout(WAIT).unwrap(), b"x");
}

#[test]
fn keys_are_edited_while_transfers_and_login_replies_go_raw() {
    let fake = fake();
    let mut spawned = wrap(fake.spawned, Some(&line_mode()));
    spawned.writer.write_all(b"ab").unwrap();
    let mut shown = [0u8; b"\r> \x1b[K\r> ab\x1b[K".len()];
    spawned.reader.read_exact(&mut shown).unwrap();
    assert_eq!(&shown, b"\r> \x1b[K\r> ab\x1b[K");
    assert!(fake.keys.try_recv().is_err());
    spawned.writer.write_all(b"\r").unwrap();
    assert_eq!(fake.keys.recv_timeout(WAIT).unwrap(), b"ab\r");
    spawned.raw.as_mut().unwrap().write_all(b"\x18B0\r").unwrap();
    assert_eq!(fake.raw.recv_timeout(WAIT).unwrap(), b"\x18B0\r");
    fake.output.send(b"login:".to_vec()).unwrap();
    assert_eq!(fake.raw.recv_timeout(WAIT).unwrap(), b"admin\r");
    assert!(fake.keys.try_recv().is_err());
}

#[test]
fn output_ends_when_the_session_does() {
    let fake = fake();
    let mut spawned = wrap(fake.spawned, Some(&line_mode()));
    fake.output.send(b"bye".to_vec()).unwrap();
    drop(fake.output);
    let mut text = Vec::new();
    spawned.reader.read_to_end(&mut text).unwrap();
    assert_eq!(text, b"\r> \x1b[K\r\x1b[Kbye\r\n\r> \x1b[K");
    assert_eq!((spawned.wait)(), Some(0));
}

#[test]
fn protected_input_bypasses_local_echo_and_editor_history() {
    let fake = fake();
    let mut spawned = wrap(fake.spawned, Some(&line_mode()));
    spawned.writer.write_all(b"public\r").unwrap();
    assert_eq!(fake.keys.recv_timeout(WAIT).unwrap(), b"public\r");
    let protected = spawned.pty.protected_writer();
    for bytes in [b"private-value\r".as_slice(), b"another-value"] {
        if let Some(send) = &protected { send(bytes.to_vec()).unwrap(); }
        else { spawned.writer.write_all(bytes).unwrap(); }
        assert_eq!(fake.keys.recv_timeout(WAIT).unwrap(), bytes);
    }
    spawned.writer.write_all(b"\x1b[A\r").unwrap();
    assert_eq!(fake.keys.recv_timeout(WAIT).unwrap(), b"public\r");
    drop(fake.output);
    let mut echo = String::new();
    spawned.reader.read_to_string(&mut echo).unwrap();
    assert!(!echo.contains("value"));
    assert!(fake.raw.try_recv().is_err());
}

#[test]
fn prompt_fill_bypasses_line_editor_echo() {
    use crate::session::{OutputFlow, RawOutput, Session, Start};
    let fake = fake();
    let spawned = wrap_with_drain(fake.spawned, Some(&line_mode()), None);
    let terminal = Arc::new(aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    let (exits, ended) = unbounded();
    let raw = RawOutput::default();
    let session = Session::try_start(Start {
        log: crate::session_log::Log::new(None, Arc::new(|_, _, _| {})), log_job: None,
        flow: OutputFlow::new(|| {}), raw_output: raw.clone(), window: 1, pane: 1,
        downloads: Default::default(), exits, notes: unbounded().0,
    }, spawned, terminal).ok().unwrap();
    assert!(!session.fill_secret(session.id() + 1, "stale".into()));
    assert!(session.fill_secret(session.id(), "test-value".to_owned()));
    assert_eq!(fake.keys.recv_timeout(WAIT).unwrap(), b"test-value\r");
    drop(fake.output);
    ended.recv_timeout(WAIT).unwrap();
    assert!(!String::from_utf8_lossy(&raw.snapshot()).contains("test-value"));
}

#[test]
fn exit_follows_final_delivered_slice() {
    use crate::session::{OutputFlow, RawOutput, Session, Start};
    let mut fake = fake();
    let (ready, waiting) = unbounded();
    fake.spawned.wait = Box::new(move || { ready.send(()).unwrap(); Some(7) });
    let terminal = Arc::new(aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    let (exits, ended) = unbounded();
    let raw = RawOutput::default();
    let session = Session::try_start(Start {
        log: crate::session_log::Log::new(None, Arc::new(|_, _, _| {})), log_job: None,
        flow: OutputFlow::new(|| {}), raw_output: raw.clone(), window: 2, pane: 3,
        downloads: Default::default(), exits, notes: unbounded().0,
    }, fake.spawned, terminal.clone()).ok().unwrap();
    waiting.recv_timeout(WAIT).unwrap();
    let last = b"final line\x1b]133;D;7\x07";
    fake.output.send(last.to_vec()).unwrap();
    drop(fake.output);
    assert_eq!(ended.recv_timeout(WAIT).unwrap(), (2, 3, session.id(), Some(7)));
    assert_eq!(raw.snapshot(), last);
    assert!(terminal.lock().screen_text().contains("final line"));
}

#[test]
fn writer_error_is_reported_once_while_reader_is_live() {
    use crate::session::{OutputFlow, RawOutput, Session, SessionEvent, Start};
    struct Partial(Sender<u8>);
    impl Write for Partial {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() == 1 { return Err(io::ErrorKind::BrokenPipe.into()); }
            self.0.send(bytes[0]).unwrap();
            Ok(1)
        }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }
    let mut fake = fake();
    let (prefix, sent) = unbounded();
    fake.spawned.writer = Box::new(Partial(prefix));
    let terminal = Arc::new(aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    let (exits, ended) = unbounded();
    let (notes, events) = unbounded();
    let session = Session::try_start(Start {
        log: crate::session_log::Log::new(None, Arc::new(|_, _, _| {})), log_job: None,
        flow: OutputFlow::new(|| {}), raw_output: RawOutput::default(), window: 2, pane: 3,
        downloads: Default::default(), exits, notes,
    }, fake.spawned, terminal.clone()).ok().unwrap();
    session.write(b"ab".to_vec());
    let (window, pane, id, event) = events.recv_timeout(WAIT).unwrap();
    assert_eq!((window, pane, id), (2, 3, session.id()));
    assert!(matches!(event, SessionEvent::InputFailed));
    assert!(!session.type_secret("x".into(), false));
    session.write(b"cd".to_vec());
    assert_eq!(sent.try_iter().collect::<Vec<_>>(), b"a");
    fake.output.send(b"still reading".to_vec()).unwrap();
    drop(fake.output);
    ended.recv_timeout(WAIT).unwrap();
    assert!(terminal.lock().screen_text().contains("still reading"));
    assert!(events.try_recv().is_err());
}

#[test]
fn blocked_input_does_not_stop_output_after_a_login_prompt() {
    struct Block(Sender<Vec<u8>>, Receiver<()>);
    impl Write for Block {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.send(bytes.to_vec()).unwrap();
            self.1.recv_timeout(WAIT).map_err(|_| io::ErrorKind::TimedOut)?;
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }
    let mut fake = fake();
    let (sent, writes) = unbounded();
    let (release, stalled) = unbounded();
    fake.spawned.raw = None;
    fake.spawned.writer = Box::new(Block(sent, stalled));
    let options = Stream { login: line_mode().login, ..Default::default() };
    let spawned = wrap(fake.spawned, Some(&options));
    let mut writer = spawned.writer;
    let input = std::thread::spawn(move || writer.write_all(b"input"));
    assert_eq!(writes.recv_timeout(WAIT).unwrap(), b"input");
    let (read, output) = unbounded();
    let mut reader = spawned.reader;
    std::thread::spawn(move || {
        let mut bytes = vec![0; 6 + 65536];
        reader.read_exact(&mut bytes).unwrap();
        read.send(bytes).unwrap();
    });
    fake.output.send(b"login:".to_vec()).unwrap();
    fake.output.send(vec![b'x'; 65536]).unwrap();
    assert_eq!(&output.recv_timeout(WAIT).unwrap()[6..], vec![b'x'; 65536]);
    release.send(()).unwrap();
    input.join().unwrap().unwrap();
    assert_eq!(writes.recv_timeout(WAIT).unwrap(), b"admin\r");
    release.send(()).unwrap();
}

struct Burst {
    left: usize,
    sent: Sender<usize>,
}

impl Read for Burst {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 { return Ok(0); }
        for pair in out.chunks_exact_mut(2) { pair.copy_from_slice(b"x\n"); }
        self.left -= 1;
        let _ = self.sent.send(out.len());
        Ok(out.len())
    }
}

fn bursts() -> [(Stream, &'static str, usize); 2] {
    [
        (Stream { timestamps: Some(true), ..Stream::default() }, "timestamps", 128),
        (Stream { output: Some(aster_core::profile::OutputMode::Hex), ..Stream::default() }, "hex", 1024),
    ]
}

#[test]
fn transformed_backlog() {
    for (options, mode, left) in bursts() {
        let (sent, reads) = unbounded();
        let mut child = fake().spawned;
        child.reader = Box::new(Burst { left, sent });
        let display = Arc::new(Display::default());
        let mut spawned = wrap_display(child, options.options(), None, display.clone());
        let queued = display.wait_full();
        let read: usize = reads.try_iter().sum();
        assert_eq!(queued, crate::session_output::DISPLAY_LIMIT);
        assert!(read < left * 65536);
        eprintln!("backlog mode={mode} input_bytes={} queued_bytes={queued} read_bytes={read}", left * 65536);
        spawned.pty.kill();
        assert_eq!(reads.recv_timeout(WAIT), Err(crossbeam_channel::RecvTimeoutError::Disconnected));
        assert_eq!(io::copy(&mut spawned.reader, &mut io::sink()).unwrap(), queued as u64);
        assert_eq!((spawned.wait)(), Some(0));
    }
}
