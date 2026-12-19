use super::*;

fn wrap(spawned: Spawned, stream: Option<&Stream>) -> Spawned {
    Prepared::new(stream).unwrap().wrap(spawned)
}

fn wrap_with_drain(spawned: Spawned, stream: Option<&Stream>, timeout: Option<Duration>) -> Spawned {
    Prepared::new(stream).unwrap().attach(spawned, timeout)
}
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
    fake.spawned.wait = Box::new(|| Some(7));
    let terminal = Arc::new(aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    let (exits, ended) = unbounded();
    let raw = RawOutput::default();
    let (events, order) = unbounded();
    let mut flow = OutputFlow::new(|| {});
    let trace = |label| {
        let events = events.clone();
        let raw = raw.clone();
        let terminal = terminal.clone();
        Arc::new(move || {
            events.send((label, raw.snapshot(), terminal.lock().screen_text())).unwrap();
        }) as aster_core::app::Wake
    };
    flow.observe_delivery(trace("draining"), trace("output"), trace("exit"));
    let session = Session::try_start(Start {
        log: crate::session_log::Log::new(None, Arc::new(|_, _, _| {})), log_job: None,
        flow, raw_output: raw.clone(), window: 2, pane: 3,
        downloads: Default::default(), exits, notes: unbounded().0,
    }, fake.spawned, terminal.clone()).ok().unwrap();
    let (first, before, _) = order.recv_timeout(WAIT).unwrap();
    assert_eq!(first, "draining");
    assert!(before.is_empty());
    assert!(ended.is_empty());
    let last = b"final line\x1b]133;D;7\x07";
    fake.output.send(last.to_vec()).unwrap();
    drop(fake.output);
    assert_eq!(ended.recv_timeout(WAIT).unwrap(), (2, 3, session.id(), Some(7)));
    for event in ["output", "exit"] {
        let (actual, bytes, screen) = order.recv_timeout(WAIT).unwrap();
        assert_eq!(event, actual);
        assert_eq!(bytes, last);
        assert!(screen.contains("final line"));
    }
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
    assert!(session.input(crate::session::SessionInput::Keys(b"ab".to_vec())));
    let (window, pane, id, event) = events.recv_timeout(WAIT).unwrap();
    assert_eq!((window, pane, id), (2, 3, session.id()));
    assert!(matches!(event, SessionEvent::InputFailed(io::ErrorKind::BrokenPipe)));
    assert!(!session.type_secret("x".into(), false));
    session.move_output(OutputFlow::new(|| {}));
    assert!(!session.accepts_input());
    assert!(!session.input(crate::session::SessionInput::Keys(b"cd".to_vec())));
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
        for pair in out.as_chunks_mut::<2>().0 { pair.copy_from_slice(b"x\n"); }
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
        let mut spawned = wrap_display(child, options.options(), None, display.clone(), crate::worker::Worker::prepare("test".into()).unwrap());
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

#[test]
fn login_blocks_environment_until_the_final_reply_is_flushed() {
    struct Block(Sender<()>, Receiver<()>);
    impl Write for Block {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            assert_eq!(data, b"\r");
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.send(()).unwrap();
            self.1.recv_timeout(WAIT).map_err(|_| io::ErrorKind::TimedOut.into())
        }
    }
    let mut fake = fake();
    let (begin, blocked) = unbounded();
    let (release, gate) = unbounded();
    fake.spawned.raw = Some(Box::new(Block(begin, gate)));
    let options = Stream { login: Some(vec![LoginStep { expect: "Aster-".into(), send: r"\r".into(), ..Default::default() }]), ..Default::default() };
    let mut session = wrap(fake.spawned, Some(&options));
    fake.output.send(b"Aster-".to_vec()).unwrap();
    blocked.recv_timeout(WAIT).unwrap();
    let mut marker = [0; 6];
    session.reader.read_exact(&mut marker).unwrap();
    assert_eq!(&marker, b"Aster-");
    assert!(!session.pty.login_ready());
    release.send(()).unwrap();
    session.writer.write_all(b"next").unwrap();
    assert!(session.pty.login_ready());
}

#[test]
fn silent_descendant_releases_direct_and_transformed_readers() {
    use crate::session::{OutputFlow, Session, Start};
    struct Silent {
        waiting: Sender<()>,
        release: Sender<()>,
        signal: Receiver<()>,
    }
    impl Pty for Silent {
        fn pid(&self) -> u32 { 4 }
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) {}
        fn output_may_stay_open(&self) -> bool { true }
        fn host_readable(&self) -> io::Result<bool> {
            self.waiting.send(()).unwrap();
            self.signal.recv_timeout(WAIT).map_err(|_| io::ErrorKind::TimedOut)?;
            Ok(false)
        }
        fn wake_host_reader(&self) { let _ = self.release.send(()); }
    }
    struct Slave(Sender<()>, Receiver<()>, Sender<()>);
    impl Read for Slave {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            let _ = self.0.send(());
            let _ = self.1.recv_timeout(WAIT);
            Ok(0)
        }
    }
    impl Drop for Slave {
        fn drop(&mut self) { let _ = self.2.send(()); }
    }
    for transformed in [false, true] {
        let (waiting, entered) = unbounded();
        let (release, signal) = unbounded();
        let (_slave, alive) = unbounded();
        let (released, dropped) = unbounded();
        let mut fake = fake();
        fake.spawned.pty = Box::new(Silent { waiting: waiting.clone(), release, signal });
        fake.spawned.reader = Box::new(Slave(waiting, alive, released));
        fake.spawned.wait = Box::new(move || { entered.recv_timeout(WAIT).unwrap(); Some(7) });
        let options = Stream { timestamps: Some(true), ..Default::default() };
        let spawned = wrap_with_drain(fake.spawned, transformed.then_some(&options), Some(Duration::ZERO));
        let terminal = Arc::new(aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
        let (exits, ended) = unbounded();
        let session = Session::try_start(Start {
            log: crate::session_log::Log::new(None, Arc::new(|_, _, _| {})), log_job: None,
            flow: OutputFlow::new(|| {}), raw_output: Default::default(), window: 2, pane: 3,
            downloads: Default::default(), exits, notes: unbounded().0,
        }, spawned, terminal.clone()).ok().unwrap();
        assert_eq!(ended.recv_timeout(WAIT).unwrap(), (2, 3, session.id(), Some(7)));
        dropped.recv_timeout(Duration::from_secs(1)).unwrap();
        drop(session);
    }
}

#[test]
fn transform_worker_failure_prevents_opening_the_transport() {
    crate::worker::fail_after(0);
    assert!(Prepared::spawn(Some(&line_mode()), || panic!("opened transport")).is_err());
    assert!(crate::worker::Worker::prepare("following".into()).is_ok());
}

#[test]
fn writer_flush_failure_disables_input_and_retains_its_category() {
    struct Closed;
    impl Write for Closed {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> { Ok(data.len()) }
        fn flush(&mut self) -> io::Result<()> { Err(io::Error::new(io::ErrorKind::BrokenPipe, "sensitive")) }
    }
    use crate::session::{OutputFlow, RawOutput, Session, SessionEvent, Start};
    let mut fake = fake();
    fake.spawned.writer = Box::new(Closed);
    let (notes, events) = unbounded();
    let terminal = Arc::new(aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    let session = Session::try_start(Start {
        log: crate::session_log::Log::new(None, Arc::new(|_, _, _| {})), log_job: None,
        flow: OutputFlow::new(|| {}), raw_output: RawOutput::default(), window: 2, pane: 3,
        downloads: Default::default(), exits: unbounded().0, notes,
    }, fake.spawned, terminal).ok().unwrap();
    assert!(session.input(crate::session::SessionInput::Keys(vec![1])));
    let event = events.recv_timeout(WAIT).unwrap().3;
    assert!(!session.accepts_input());
    assert!(matches!(event, SessionEvent::InputFailed(io::ErrorKind::BrokenPipe)));
}

#[test]
fn segmented_echo_one_ticket() {
    let len = 8 * 1024 * 1024;
    let mut editor = Outgoing::new(&line_mode().options());
    for block in vec![b'x'; len].chunks(16384) { editor.feed_echo(block); }
    let (_, edit) = editor.feed_echo(b"\x1b[D");
    let display = Arc::new(Display::default());
    let mut reader = display.reader(unbounded().0);
    let echo = editor.device_echo(b"ok".to_vec(), aster_vt::character_width);
    let line = edit.segments().find(|s| s.len() == len).unwrap();
    let shared: usize = echo.segments().filter(|s| s.as_ptr() == line.as_ptr()).map(<[u8]>::len).sum();
    let total = echo.segments().map(<[u8]>::len).sum::<usize>();
    eprintln!("echo_shared_bytes={shared} echo_total={total}");
    assert_eq!(shared, len * 2 - 1);
    let first = display.stage_echo(echo);
    let empty = display.stage_echo(Default::default());
    let second = display.stage(b"tail".to_vec());
    display.finish();
    std::thread::scope(|scope| {
        let late = scope.spawn(move || empty() && second());
        let early = scope.spawn(first);
        assert_eq!(display.wait_full(), crate::session_output::DISPLAY_LIMIT);
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        assert!(early.join().unwrap() && late.join().unwrap());
        assert_eq!(bytes.len(), total + 4);
        assert!(bytes.ends_with(b"xtail"));
        assert_eq!(bytes.iter().filter(|&&b| b == b'x').count(), len * 2 - 1);
    });
}

#[test]
fn wrapped_reader_retries_interrupted() {
    struct Interrupted(u8);
    impl Read for Interrupted {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            self.0 += 1;
            if self.0 == 1 { return Err(io::ErrorKind::Interrupted.into()); }
            if self.0 > 2 { return Ok(0); }
            out[..2].copy_from_slice(b"ok");
            Ok(2)
        }
    }
    let mut fake = fake();
    fake.spawned.reader = Box::new(Interrupted(0));
    let mut spawned = wrap(fake.spawned, Some(&line_mode()));
    let mut output = Vec::new();
    spawned.reader.read_to_end(&mut output).unwrap();
    assert!(output.windows(2).any(|s| s == b"ok"));
}
