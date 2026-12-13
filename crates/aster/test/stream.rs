use super::*;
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
    let session = Session::start(Start {
        log: crate::session_log::Log::new(None, Arc::new(|_, _, _| {})), log_job: None,
        flow: OutputFlow::new(|| {}), raw_output: raw.clone(), window: 1, pane: 1,
        downloads: Default::default(), exits, notes: unbounded().0,
    }, spawned, terminal);
    assert!(!session.fill_secret(session.id() + 1, "stale".into()));
    assert!(session.fill_secret(session.id(), "test-value".to_owned()));
    assert_eq!(fake.keys.recv_timeout(WAIT).unwrap(), b"test-value\r");
    drop(fake.output);
    ended.recv_timeout(WAIT).unwrap();
    assert!(!String::from_utf8_lossy(&raw.snapshot()).contains("test-value"));
}
