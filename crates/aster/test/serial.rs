use super::*;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn owned_keys() {
    use crate::session_writer::{allocations, Out, Prompts, Writer};
    for (len, direct) in [(1, false), (32, false), (1, true), (32, true)] {
        let (sender, received) = bounded(100_000);
        let terminal = Arc::new(aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
        let keys = direct.then(|| Line(sender.clone(), Arc::default()).key_sender().unwrap());
        let mut writer = Writer { writer: Box::new(Keys(sender)), raw: None, keys, transfer: None, protected: None, terminal, prompts: Prompts::new() };
        let (tx, rx) = bounded(100_000);
        for _ in 0..100_000 { tx.send(Out::Keys(vec![42; len])).unwrap(); }
        drop(tx);
        let (calls, _, bytes) = allocations(|| writer.run(rx, false).unwrap());
        assert_eq!(received.len(), 100_000);
        eprintln!("owned_keys len={len} direct={direct} calls={calls} bytes={bytes}");
        if direct { assert_eq!((calls, bytes), (0, 0)); }
    }
}

#[test]
fn direct_keys_preserve_allocation_and_order() {
    use crate::session_writer::{Out, Prompts, Writer};
    use aster_proto::transfer_write::{Transfer, WriteWindow};
    let (sender, received) = unbounded();
    let line = Line(sender.clone(), Arc::default());
    let terminal = Arc::new(aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    let mut writer = Writer { writer: Box::new(Keys(sender)), raw: None, keys: line.key_sender(), transfer: line.transfer_writer(), protected: None, terminal, prompts: Prompts::new() };
    let (tx, rx) = unbounded();
    let mut window = WriteWindow::default();
    let block = window.try_reserve(&Transfer::new(3), 1).unwrap();
    let keys = vec![1, 2];
    let address = keys.as_ptr();
    tx.send(Out::Keys(keys)).unwrap();
    tx.send(Out::Block(vec![3], block)).unwrap();
    let mut large = Vec::with_capacity(4096);
    large.push(4);
    tx.send(Out::Keys(large)).unwrap();
    drop(tx);
    writer.run(rx, false).unwrap();
    let Input::Data(first) = received.recv().unwrap() else { panic!() };
    assert_eq!(first.as_ptr(), address);
    let Input::Transfer(bytes, receipt) = received.recv().unwrap() else { panic!() };
    assert_eq!(bytes, [3]);
    assert!(window.try_recv().is_err());
    receipt.complete(Ok(()));
    assert!(window.try_recv().unwrap().outcome.is_ok());
    let Input::Data(last) = received.recv().unwrap() else { panic!() };
    assert_eq!(last, [4]);
    assert!(last.capacity() <= 64);
    drop(received);
    assert_eq!(line.key_sender().unwrap()(vec![5]).unwrap_err().kind(), io::ErrorKind::BrokenPipe);
}

#[test]
fn wrapped_serial_replies_share_the_window_and_cancel_independently() {
    use crate::session::{OutputFlow, Session, SessionEvent, Start};
    use crate::zmodem::Note;
    use aster_zmodem::frame::{abort_sequence, hex_header, Header, ZRQINIT};
    use aster_proto::transfer_write::MAX_BLOCKS;
    let stream = Stream { login: Some(vec![aster_core::profile::LoginStep { expect: "login:".into(), send: "reply".into(), ..Default::default() }]), ..Default::default() };
    let mut serial = Serial::new("COM3:19200,8N1,slow", Some(stream)).unwrap();
    let (device, output) = unbounded();
    let (input, driver) = unbounded();
    let (finished, exit) = bounded(1);
    let (_feedback, control) = unbounded();
    let spawned = serial.connect_with(move |_| Ok(session::Connection { output, input, exit, control }), |_| {}, |s| panic!("{s}")).unwrap();
    assert!(spawned.pty.key_sender().is_none());
    let terminal = Arc::new(aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    let (notes, events) = unbounded();
    let (exits, ended) = unbounded();
    let session = Session::try_start(Start {
        log: crate::session_log::Log::new(None, Arc::new(|_, _, _| {})), log_job: None,
        flow: OutputFlow::new(|| {}), raw_output: Default::default(), window: 1, pane: 2,
        downloads: Default::default(), exits, notes,
    }, spawned, terminal).ok().unwrap();
    device.send(b"login:".to_vec()).unwrap();
    assert_eq!(driver.recv_timeout(WAIT).unwrap(), Input::Data(b"reply".to_vec()));
    let offer = hex_header(Header::at(ZRQINIT, 0));
    device.send(offer.clone()).unwrap();
    assert!(matches!(events.recv_timeout(WAIT).unwrap().3, SessionEvent::Transfer(Note::Incoming)));
    session.accept_transfer();
    assert!(matches!(events.recv_timeout(WAIT).unwrap().3, SessionEvent::Transfer(Note::Running)));
    let Input::Transfer(_, first) = driver.recv_timeout(WAIT).unwrap() else { panic!() };
    let mut receipts = vec![first];
    device.send(offer.repeat(MAX_BLOCKS)).unwrap();
    for _ in 1..MAX_BLOCKS {
        let Input::Transfer(_, receipt) = driver.recv_timeout(WAIT).unwrap() else { panic!() };
        receipts.push(receipt);
    }
    session.cancel_transfer();
    assert!(matches!(events.recv_timeout(WAIT).unwrap().3, SessionEvent::Transfer(Note::Ended)));
    assert_eq!(driver.recv_timeout(WAIT).unwrap(), Input::Data(abort_sequence().to_vec()));
    assert!(receipts.iter().all(|receipt| receipt.cancelled()));
    drop(receipts);
    drop(device);
    finished.send(0).unwrap();
    ended.recv_timeout(WAIT).unwrap();
}

fn failed_attempt(serial: &mut Serial) -> Option<u32> {
    let (notice, received) = bounded(1);
    let mut spawned = serial.connect_with(|_| Err("port unavailable".into()), |_| panic!("confirmed"), move |s| notice.send(s).unwrap()).unwrap();
    let wait = std::thread::spawn(spawned.wait);
    let mut output = String::new();
    spawned.reader.read_to_string(&mut output).unwrap();
    assert!(output.is_empty());
    assert_eq!(received.recv_timeout(WAIT).unwrap(), "port unavailable");
    wait.join().unwrap()
}

#[test]
fn initial_open_failure_uses_the_normal_exit_path() {
    let mut serial = Serial::new("COM3:19200", None).unwrap();
    let code = failed_attempt(&mut serial);
    assert_eq!(code, Some(1));
    assert!(!serial.disconnected(code));
}

#[test]
fn unplug_retries_the_same_port_and_settings_until_it_opens_again() {
    let mut serial = Serial::new("COM3:19200,7E2,rtscts,slow", None).unwrap();
    for rate in [19200, 38400] {
        let expected = settings::parse(&format!("COM3:{rate},7E2,rtscts,slow")).unwrap();
        let (device, output) = unbounded();
        let (input, from_host) = unbounded();
        let (unplug, exit) = bounded(1);
        let (feedback, control) = unbounded();
        let (notice, received) = unbounded();
        let (confirm, confirmed) = unbounded();
        let mut spawned = serial.connect_with(move |settings| {
            assert_eq!(settings, &expected);
            Ok(session::Connection { output, input, exit, control })
        }, move |baud| confirm.send(baud).unwrap(), move |s| notice.send(s).unwrap()).unwrap();
        assert_eq!(serial.keys(b"\x1b"), KeysAction::Write);
        let wait = std::thread::spawn(spawned.wait);
        spawned.writer.write_all(b"hello").unwrap();
        assert_eq!(from_host.recv_timeout(WAIT).unwrap(), Input::Data(b"hello".to_vec()));
        let deliver = |command| {
            let Some(crate::session_writer::Out::SerialControl(input, message)) = command else { panic!() };
            input.send(message).unwrap();
        };
        deliver(serial.control(SerialControl::Baud(38400)));
        deliver(serial.control(SerialControl::Break));
        assert_eq!(from_host.recv_timeout(WAIT).unwrap(), Input::SetBaud(38400));
        assert_eq!(from_host.recv_timeout(WAIT).unwrap(), Input::Break);
        feedback.send(DriverControl::Baud(38400)).unwrap();
        deliver(serial.control(SerialControl::Baud(65432)));
        assert_eq!(from_host.recv_timeout(WAIT).unwrap(), Input::SetBaud(65432));
        feedback.send(DriverControl::BaudFailed(65432, "unsupported rate".into())).unwrap();
        feedback.send(DriverControl::BreakFailed("line unavailable".into())).unwrap();
        drop(feedback);
        device.send(b"final bytes".to_vec()).unwrap();
        drop(device);
        unplug.send(1).unwrap();
        let mut output = Vec::new();
        spawned.reader.read_to_end(&mut output).unwrap();
        assert_eq!(output, b"final bytes");
        assert!(serial.disconnected(wait.join().unwrap()));
        assert_eq!(confirmed.try_iter().collect::<Vec<_>>(), [rate, 38400]);
        assert!(received.recv_timeout(WAIT).unwrap().contains("unsupported rate"));
        assert!(received.recv_timeout(WAIT).unwrap().contains("line unavailable"));
        assert_eq!(serial.keys(b"\x1b[A"), KeysAction::Ignore);
        assert_eq!(serial.keys(b"hello\r"), KeysAction::Ignore);
        assert_eq!(serial.keys(b"\r"), KeysAction::Reconnect);
        let code = failed_attempt(&mut serial);
        assert!(serial.disconnected(code));
        assert_eq!(serial.keys(b"\x1b"), KeysAction::Close);
        assert_eq!(serial.keys(b"\n"), KeysAction::Reconnect);
    }
}

#[test]
fn line_mode_finishes_cleanly_when_the_user_closes_an_open_port() {
    let stream = Stream { input: Some(aster_core::profile::InputMode::Line), ..Stream::default() };
    let mut serial = Serial::new("COM4", Some(stream)).unwrap();
    let (device, output) = unbounded();
    let (input, from_host) = unbounded();
    let (closed, exit) = bounded(1);
    let (_feedback, control) = unbounded();
    let mut spawned = serial.connect_with(move |_| Ok(session::Connection { output, input, exit, control }), |_| {}, |s| panic!("{s}")).unwrap();
    let wait = std::thread::spawn(spawned.wait);
    spawned.writer.write_all(b"ab").unwrap();
    assert!(from_host.try_recv().is_err());
    spawned.writer.write_all(b"\r").unwrap();
    assert_eq!(from_host.recv_timeout(WAIT).unwrap(), Input::Data(b"ab\r".to_vec()));
    spawned.pty.kill();
    assert_eq!(from_host.recv_timeout(WAIT).unwrap(), Input::Close);
    device.send(b"last response".to_vec()).unwrap();
    drop(device);
    closed.send(0).unwrap();
    let mut output = String::new();
    spawned.reader.read_to_string(&mut output).unwrap();
    assert!(output.contains("last response"));
    let code = wait.join().unwrap();
    assert_eq!(code, Some(0));
    assert!(!serial.disconnected(code));
}

#[test]
fn serial_backlog() {
    let (keys, incoming) = unbounded();
    let (device, output) = unbounded();
    let (input, commands) = unbounded();
    let (finished, exit) = bounded(1);
    let (_feedback, control) = unbounded();
    let downstream = Display::default();
    for _ in 0..2048 { device.send(vec![42; 4096]).unwrap(); }
    drop(device);
    finished.send(0).unwrap();
    let connection = session::Connection { output, input, exit, control };
    let mut overflow = false;
    let code = forward(connection, &incoming, &downstream, |_| {}, || overflow = true);
    drop(keys);
    downstream.finish();
    let queued = downstream.wait_full();
    eprintln!("backlog mode=serial input_bytes=8388608 queued_bytes={queued} exit={code:?}");
    assert!(overflow);
    assert_eq!(queued, crate::session_output::DISPLAY_LIMIT);
    assert_eq!(code, Some(1));
    assert_eq!(commands.try_recv().unwrap(), Input::Close);
}

#[test]
fn serial_rollback_never_opens_port() {
    use crate::session::{OutputFlow, RawOutput, Session, Start};
    use aster_vt::{Size, Terminal};
    let (spawns, worker) = crate::local_spawn::LocalSpawns::new().unwrap();
    let (events, received) = unbounded();
    for failure in 0..3 {
        let options = Stream { timestamps: Some(true), ..Default::default() };
        let mut serial = Serial::new("COM3:19200", Some(options)).unwrap();
        let opened = events.clone();
        let spawned = serial.connect_with(move |_| {
            opened.send("open").unwrap();
            let (_device, output) = unbounded();
            let (input, _driver) = unbounded();
            let (_done, exit) = bounded(1);
            let (_feedback, control) = unbounded();
            opened.send("connected").unwrap();
            Ok(session::Connection { output, input, exit, control })
        }, |_| {}, |_| {}).unwrap();
        let terminal = Arc::new(aster_vt::FairMutex::new(Terminal::new(Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
        let start = Start {
            log: crate::session_log::Log::new(None, Arc::new(|_, _, _| {})), log_job: None,
            flow: OutputFlow::new(|| {}), raw_output: RawOutput::default(), window: 1, pane: 2,
            downloads: Default::default(), exits: unbounded().0, notes: unbounded().0,
        };
        crate::worker::fail_after(failure);
        let (_, mut child) = Session::try_start(start, spawned, terminal).err().unwrap();
        let done = events.clone();
        let wait = child.wait;
        child.wait = Box::new(move || {
            let code = wait();
            done.send("cleaned").unwrap();
            code
        });
        spawns.rollback(*child, false);
        assert_eq!(received.recv_timeout(WAIT).unwrap(), "cleaned");
    }
    drop(spawns);
    worker.finish();
}

#[test]
fn overrun_survives_the_last_clear_screen_block() {
    let mut serial = Serial::new("COM3:19200", None).unwrap();
    let (device, output) = unbounded();
    let (input, commands) = unbounded();
    let (finished, exit) = bounded(1);
    let (_feedback, control) = unbounded();
    let (notice, in_band) = unbounded();
    let tail = b"\x1b[2J\x1b]";
    device.send(vec![42; crate::session_output::DISPLAY_LIMIT - tail.len()]).unwrap();
    device.send(tail.to_vec()).unwrap();
    device.send(vec![1]).unwrap();
    let mut spawned = serial.connect_with(move |_| Ok(session::Connection { output, input, exit, control }), |_| {}, move |s| notice.send(s).unwrap()).unwrap();
    let wait = std::thread::spawn(spawned.wait);
    assert_eq!(commands.recv_timeout(WAIT).unwrap(), Input::Close);
    finished.send(0).unwrap();
    let mut bytes = Vec::new();
    spawned.reader.read_to_end(&mut bytes).unwrap();
    assert!(bytes.ends_with(tail));
    assert_eq!(wait.join().unwrap(), Some(1));
    assert!(in_band.is_empty());
    assert_eq!(serial.take_overrun().as_deref(), Some(aster_core::i18n::t("remote output exceeds the size limit")));
    assert_eq!(serial.take_overrun(), None);
}

#[test]
fn queued_serial_commands_cannot_overtake_keys() {
    use crate::session_writer::{Out, Prompts, Writer};
    let (sender, received) = unbounded();
    let mut serial = Serial::new("COM3:19200", None).unwrap();
    serial.input = Some(sender.clone());
    let terminal = Arc::new(aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    let mut writer = Writer { writer: Box::new(Keys(sender)), raw: None, keys: None, transfer: None, protected: None, terminal, prompts: Prompts::new() };
    let (tx, rx) = unbounded();
    tx.send(Out::Keys(vec![1])).unwrap();
    tx.send(serial.control(SerialControl::Baud(57600)).unwrap()).unwrap();
    tx.send(Out::Keys(vec![2])).unwrap();
    tx.send(serial.control(SerialControl::Break).unwrap()).unwrap();
    drop(tx);
    writer.run(rx, true).unwrap();
    assert_eq!(received.try_iter().collect::<Vec<_>>(), [Input::Data(vec![1]), Input::SetBaud(57600), Input::Data(vec![2]), Input::Break]);
}

#[test]
fn manual_disconnect_replaces_terminal_before_prompt() {
    use aster_core::app::{App, Effect};
    let mut profile = Profile::new("serial:test", "Test", "", &[]);
    profile.serial = Some("COM3:19200,8N1".into());
    let mut app = App::new(Default::default(), vec![], true, None, Arc::new(|| {}));
    app.set_viewport(1400, 700, 1.0);
    app.open_tab(profile);
    app.frame(&mut aster_gfx::text::Gfx::new(crate::handler::Font, 1024), false);
    let pane = app.take_effects().into_iter().find_map(|e| match e {
        Effect::Spawn { pane, .. } => Some(pane),
        _ => None,
    }).unwrap();
    let old = app.focused_terminal().unwrap();
    old.lock().feed(b"previous\r\n\x1b[?1049h\x1b]0;unfinished");
    prepare_retry_prompt(&mut app, pane);
    let current = app.terminal(pane).unwrap().clone();
    assert!(!Arc::ptr_eq(&old, &current));
    old.lock().feed(b"stale\x07\x1b[6n");
    app.woken();
    let output = current.lock().buffer_text();
    assert!(output.contains("previous"));
    assert!(output.contains(aster_core::i18n::serial_disconnected()), "{output}");
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
}

#[test]
fn late_serial_scan_does_not_choose_port() {
    for late in [true, false] {
        let mut scans = Scans::default();
        let key = (1, 7);
        let old = scans.start(key);
        let new = scans.start(key);
        if !late { assert!(!scans.accept(key, old)); }
        assert!(scans.accept(key, new));
        assert!(!scans.accept(key, old));
        assert!(!scans.accept(key, new));
        let ready = scans.start(key);
        assert!(scans.accept(key, ready));
        let moved = scans.start(key);
        scans.cancel(key);
        assert!(!scans.accept(key, moved));
        let closed = scans.start(key);
        scans.close_window(1);
        assert!(!scans.accept(key, closed));
    }
}
