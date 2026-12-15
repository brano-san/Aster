use super::*;
use crossbeam_channel::RecvTimeoutError;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Instant;

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn unavailable_frame_modes_are_reported_before_opening_the_port() {
    let cases = if cfg!(windows) {
        &[("absent,8N1,xany", "XANY flow control is unavailable on this platform.")][..]
    } else {
        &[
            ("absent,8M1", "Mark and space parity are unavailable on this platform."),
            ("absent,8N1.5", "1.5 stop bits are unavailable on this platform."),
        ][..]
    };
    for &(spec, expected) in cases {
        let settings = crate::settings::parse(spec).unwrap();
        let result = open(&settings, |_, _| panic!("unsupported mode reached the driver"));
        assert_eq!(result.err().as_deref(), Some(expected));
    }
}

#[derive(Default)]
struct State {
    to_host: VecDeque<u8>,
    full_reads: bool,
    from_host: Vec<u8>,
    write_sizes: Vec<usize>,
    bauds: Vec<u32>,
    controls_at: Vec<usize>,
    breaks: usize,
    timeouts: usize,
    probe_retries: bool,
    read_calls: usize,
    write_calls: usize,
    read_failure: bool,
    write_failure: bool,
    stall_write: bool,
    clone_failure: bool,
    control_failure: bool,
}

#[derive(Default)]
struct Line {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Clone, Default)]
struct Device(Arc<Line>);

impl Device {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap()
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.0.changed.notify_all();
    }

    fn send(&self, bytes: &[u8]) {
        self.update(|state| state.to_host.extend(bytes));
    }

    fn wait_for<T>(&self, mut probe: impl FnMut(&State) -> Option<T>) -> T {
        let deadline = Instant::now() + WAIT;
        let mut state = self.lock();
        loop {
            if let Some(value) = probe(&state) {
                return value;
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .expect("the device state never reached the expected value");
            state = self.0.changed.wait_timeout(state, left).unwrap().0;
        }
    }

    fn port(&self) -> Box<dyn Port> {
        Box::new(TestPort(self.clone()))
    }
}

struct TestPort(Device);

impl Read for TestPort {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let line = &self.0 .0;
        let mut state = line.state.lock().unwrap();
        if state.probe_retries {
            state.read_calls += 1;
            if !matches!(state.read_calls, 7 | 14) { return Err(ErrorKind::WouldBlock.into()); }
        }
        let (mut state, _) = line
            .changed
            .wait_timeout_while(state, Duration::from_millis(10), |s| {
                s.to_host.is_empty() && !s.read_failure
            })
            .unwrap();
        if state.read_failure {
            return Err(io::Error::new(ErrorKind::BrokenPipe, "device removed"));
        }
        if state.to_host.is_empty() {
            state.timeouts += 1;
            drop(state);
            line.changed.notify_all();
            return Err(ErrorKind::TimedOut.into());
        }
        let n = buf.len().min(state.to_host.len()).min(if state.probe_retries { 1 } else if state.full_reads { buf.len() } else { 3 });
        for (slot, byte) in buf.iter_mut().zip(state.to_host.drain(..n)) {
            *slot = byte;
        }
        if state.full_reads { line.changed.notify_all(); }
        Ok(n)
    }
}

impl Write for TestPort {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let buf = {
            let mut state = self.0.lock();
            if state.probe_retries {
                state.write_calls += 1;
                if !matches!(state.write_calls, 7 | 14) { return Err(ErrorKind::WouldBlock.into()); }
                &buf[..1]
            } else { buf }
        };
        if self.0.lock().stall_write {
            self.0.update(|state| state.stall_write = false);
            return Err(ErrorKind::TimedOut.into());
        }
        if self.0.lock().write_failure {
            return Err(io::Error::new(ErrorKind::BrokenPipe, "device removed"));
        }
        self.0.update(|state| {
            state.from_host.extend_from_slice(buf);
            state.write_sizes.push(buf.len());
        });
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Port for TestPort {
    fn set_baud(&mut self, baud: u32) -> io::Result<()> {
        if self.0.lock().control_failure {
            return Err(io::Error::other("unsupported baud"));
        }
        self.0.update(|state| {
            state.controls_at.push(state.from_host.len());
            state.bauds.push(baud);
        });
        Ok(())
    }

    fn send_break(&mut self) -> io::Result<()> {
        if self.0.lock().control_failure {
            return Err(io::Error::other("break unavailable"));
        }
        self.0.update(|state| {
            state.controls_at.push(state.from_host.len());
            state.breaks += 1;
        });
        Ok(())
    }

    fn try_clone_port(&self) -> io::Result<Box<dyn Port>> {
        if self.0.lock().clone_failure {
            return Err(io::Error::other("cannot clone"));
        }
        Ok(self.0.port())
    }
}

fn collect(connection: &Connection, len: usize) -> Vec<u8> {
    let mut received = Vec::new();
    while received.len() < len {
        received.extend(
            connection
                .output
                .recv_timeout(WAIT)
                .expect("output did not arrive"),
        );
    }
    received
}

fn assert_ended(connection: &Connection, code: u32) {
    assert_eq!(connection.exit.recv_timeout(WAIT), Ok(code));
    loop {
        match connection.output.recv_timeout(WAIT) {
            Ok(_) => continue,
            Err(error) => {
                assert_eq!(error, RecvTimeoutError::Disconnected);
                break;
            }
        }
    }
}

#[test]
fn bytes_sent_by_the_device_arrive_on_output_in_order() {
    let device = Device::default();
    let connection = start(device.port());
    let message: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
    device.send(&message[..400]);
    device.send(&message[400..]);
    assert_eq!(collect(&connection, message.len()), message);
}

#[test]
fn data_input_reaches_the_device() {
    let device = Device::default();
    let connection = start(device.port());
    connection
        .input
        .send(Input::Data(b"AT\r".to_vec()))
        .unwrap();
    connection
        .input
        .send(Input::Data(b"ATI\r".to_vec()))
        .unwrap();
    let written = device.wait_for(|s| (s.from_host.len() >= 7).then(|| s.from_host.clone()));
    assert_eq!(written, b"AT\rATI\r");
}

#[test]
fn slow_send_writes_one_byte_per_call_in_order() {
    let device = Device::default();
    let connection = start_with_mode(device.port(), true);
    for bytes in [b"AT".as_slice(), b"", b"\r\n"] {
        connection.input.send(Input::Data(bytes.to_vec())).unwrap();
    }
    let sizes = device.wait_for(|s| (s.from_host == b"AT\r\n").then(|| s.write_sizes.clone()));
    assert_eq!(sizes, [1, 1, 1, 1]);
}

#[test]
fn close_interrupts_a_slow_send() {
    let device = Device::default();
    let connection = start_with_mode(device.port(), true);
    connection.input.send(Input::Data(vec![42; 16_384])).unwrap();
    device.wait_for(|s| (!s.from_host.is_empty()).then_some(()));
    connection.input.send(Input::Close).unwrap();
    assert_ended(&connection, 0);
    assert!(device.lock().from_host.len() < 16_384);
}

#[test]
fn opening_requires_the_requested_baud_to_be_resolved() {
    let settings = crate::settings::parse("COM3:?").unwrap();
    assert!(open(&settings, |_, _| Ok(())).err().unwrap().contains("baud rate"));
}

#[test]
fn baud_changes_and_breaks_are_applied_to_the_port() {
    let device = Device::default();
    let connection = start(device.port());
    connection.input.send(Input::SetBaud(9600)).unwrap();
    connection.input.send(Input::Break).unwrap();
    connection.input.send(Input::SetBaud(57600)).unwrap();
    let (bauds, breaks) =
        device.wait_for(|s| (s.bauds.len() == 2).then(|| (s.bauds.clone(), s.breaks)));
    assert_eq!(bauds, [9600, 57600]);
    assert_eq!(breaks, 1);
    assert_eq!(connection.control.recv_timeout(WAIT), Ok(DriverControl::Baud(9600)));
    assert_eq!(connection.control.recv_timeout(WAIT), Ok(DriverControl::Baud(57600)));
}

#[test]
fn rejected_controls_report_the_driver_error_and_keep_the_port_open() {
    let device = Device::default();
    let connection = start(device.port());
    device.update(|s| s.control_failure = true);
    connection.input.send(Input::SetBaud(12345)).unwrap();
    connection.input.send(Input::Break).unwrap();
    assert_eq!(connection.control.recv_timeout(WAIT), Ok(DriverControl::BaudFailed(12345, "unsupported baud".into())));
    assert_eq!(connection.control.recv_timeout(WAIT), Ok(DriverControl::BreakFailed("break unavailable".into())));
    connection.input.send(Input::Data(b"AT".to_vec())).unwrap();
    device.wait_for(|s| (s.from_host == b"AT").then_some(()));
    connection.input.send(Input::Close).unwrap();
    assert_ended(&connection, 0);
    assert_eq!(connection.control.recv_timeout(WAIT), Err(RecvTimeoutError::Disconnected));
}

#[test]
fn close_ends_the_session_with_code_zero_and_closes_output() {
    let device = Device::default();
    let connection = start(device.port());
    device.send(b"hello");
    assert_eq!(collect(&connection, 5), b"hello");
    connection.input.send(Input::Close).unwrap();
    assert_ended(&connection, 0);
}

#[test]
fn dropping_every_input_sender_ends_the_session_like_close() {
    let device = Device::default();
    let Connection {
        output,
        input,
        exit,
        ..
    } = start(device.port());
    drop(input);
    assert_eq!(exit.recv_timeout(WAIT), Ok(0));
    assert_eq!(
        output.recv_timeout(WAIT),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn a_fatal_read_error_ends_the_session_with_code_one() {
    let device = Device::default();
    let connection = start(device.port());
    device.send(b"last");
    assert_eq!(collect(&connection, 4), b"last");
    device.update(|state| state.read_failure = true);
    assert_ended(&connection, 1);
}

#[test]
fn a_fatal_write_error_ends_the_session_with_code_one() {
    let device = Device::default();
    let connection = start(device.port());
    device.update(|state| state.write_failure = true);
    connection.input.send(Input::Data(b"x".to_vec())).unwrap();
    assert_ended(&connection, 1);
}

#[test]
fn read_timeouts_do_not_end_the_session() {
    let device = Device::default();
    let connection = start(device.port());
    device.wait_for(|s| (s.timeouts >= 5).then_some(()));
    assert_eq!(connection.exit.try_recv(), Err(TryRecvError::Empty));
    device.send(b"still here");
    assert_eq!(collect(&connection, 10), b"still here");
    connection.input.send(Input::Data(b"ok".to_vec())).unwrap();
    device.wait_for(|s| (s.from_host == b"ok").then_some(()));
    connection.input.send(Input::Close).unwrap();
    assert_ended(&connection, 0);
}

#[test]
fn failed_driver_start_reports_clone_and_worker_errors() {
    let device = Device::default();
    for failure in ["serial-reader", "serial-writer", "cannot clone"] {
        device.update(|s| s.clone_failure = failure == "cannot clone");
        let result = try_start(device.port(), false, |name, worker| {
            if name == failure { Err(io::Error::other(failure)) } else { spawn_worker(name, worker) }
        });
        assert_eq!(result.err().map(|e| e.to_string()).as_deref(), Some(failure));
    }
}

#[test]
fn a_port_that_cannot_be_shared_between_threads_ends_at_once_with_code_one() {
    let device = Device::default();
    device.update(|state| state.clone_failure = true);
    let connection = start(device.port());
    assert_ended(&connection, 1);
    assert_eq!(connection.control.recv_timeout(WAIT), Err(RecvTimeoutError::Disconnected));
}

#[test]
fn opening_a_missing_port_reports_its_name() {
    let settings = Settings {
        port: "aster-test-missing-port".to_owned(),
        ..Settings::default()
    };
    let error = open(&settings, |_, _| Ok(())).err().expect("a missing port must not open");
    assert!(error.contains("aster-test-missing-port"), "{error}");
}

#[test]
fn opening_with_unsupported_data_bits_is_refused_before_touching_the_port() {
    let error = open(&Settings {
        port: "P".to_owned(),
        data_bits: 9,
        ..Settings::default()
    }, |_, _| Ok(()))
    .err()
    .unwrap();
    assert!(error.contains("data bits"), "{error}");
}

#[test]
fn timed_out_write_honors_close_and_disconnection_before_retry() {
    for close in [true, false] {
        let device = Device::default();
        device.update(|s| s.stall_write = true);
        let (tx, rx) = unbounded();
        let (_live, alive) = bounded(0);
        tx.send(Input::Data(vec![1])).unwrap();
        tx.send(Input::Break).unwrap();
        if close { tx.send(Input::Close).unwrap(); }
        drop(tx);
        assert_eq!(write_loop(&mut *device.port(), &rx, &alive, unbounded().0, false), 0);
        assert!(!device.lock().stall_write);
        assert!(device.lock().from_host.is_empty());
        assert_eq!(device.lock().breaks, 0);
    }
}

#[test]
fn slow_send_orders_speed_and_break_between_blocks() {
    let device = Device::default();
    let (send, input) = unbounded();
    let (_live, alive) = bounded(0);
    for command in [Input::Data(vec![1; 100]), Input::SetBaud(115200), Input::Data(vec![2]), Input::Break] {
        send.send(command).unwrap();
    }
    let mut port = device.port();
    let writer = thread::spawn(move || write_loop(&mut *port, &input, &alive, unbounded().0, true));
    let offsets = device.wait_for(|s| (s.breaks == 1).then(|| s.controls_at.clone()));
    assert_eq!(offsets, [100, 101]);
    send.send(Input::Close).unwrap();
    assert_eq!(writer.join().unwrap(), 0);
}

#[test]
fn full_serial_queue_limits_bytes_and_interrupts_reader_on_close() {
    let device = Device::default();
    let blocks = 1024;
    device.update(|s| {
        s.full_reads = true;
        s.to_host.resize(blocks * CHUNK, 7);
    });
    let connection = start(device.port());
    let limit = connection.output.capacity().unwrap_or(blocks);
    device.wait_for(|s| (s.to_host.len() == blocks.saturating_sub(limit + 1) * CHUNK && (limit < blocks || s.timeouts > 0)).then_some(()));
    let bytes = connection.output.len() * std::mem::size_of::<[u8; CHUNK]>();
    connection.input.send(Input::SetBaud(9600)).unwrap();
    assert_eq!(connection.control.recv_timeout(WAIT), Ok(DriverControl::Baud(9600)));
    connection.input.send(Input::Close).unwrap();
    assert_ended(&connection, 0);
    assert_eq!(bytes, 262144);
}

struct Timer {
    delays: Sender<Duration>,
    tick: Receiver<Duration>,
}

thread_local! { static TIMER: std::cell::OnceCell<Timer> = const { std::cell::OnceCell::new() }; }

pub(super) fn controlled_retry(delay: Duration) -> Option<Duration> {
    TIMER.with(|timer| {
        let timer = timer.get()?;
        timer.delays.send(delay).unwrap();
        Some(timer.tick.recv_timeout(WAIT).unwrap())
    })
}

#[test]
fn would_block_limits_read_and_write_retries() {
    let device = Device::default();
    device.update(|s| {
        s.probe_retries = true;
        s.to_host.extend([1, 2]);
    });
    let (output, received) = bounded(2);
    let (stop, closed) = bounded(0);
    let (live, alive) = bounded(0);
    let (commands, input) = unbounded();
    let spawn = |work: Box<dyn FnOnce() + Send>| {
        let (delays, trace) = bounded(1);
        let (step, tick) = bounded(1);
        let task = thread::spawn(move || {
            TIMER.with(|timer| assert!(timer.set(Timer { delays, tick }).is_ok()));
            work();
        });
        (task, trace, step)
    };
    let reader = device.port();
    let mut writer = device.port();
    let (read, reads, advance_read) = spawn(Box::new(move || read_loop(reader, output, closed, live)));
    let (write, writes, advance_write) = spawn(Box::new(move || {
        assert_eq!(write_data(&mut *writer, &[3, 4, 5], &alive, &input, &mut VecDeque::new()), Err(0));
    }));
    for delay in [1, 2, 4, 8, 16, 16].into_iter().cycle().take(12) {
        assert_eq!(reads.recv_timeout(WAIT), Ok(Duration::from_millis(delay)));
        assert_eq!(writes.recv_timeout(WAIT), Ok(Duration::from_millis(delay)));
        advance_read.send(Duration::ZERO).unwrap();
        advance_write.send(Duration::ZERO).unwrap();
    }
    assert_eq!(reads.recv_timeout(WAIT), Ok(Duration::from_millis(1)));
    assert_eq!(writes.recv_timeout(WAIT), Ok(Duration::from_millis(1)));
    assert_eq!(received.try_iter().flatten().collect::<Vec<_>>(), [1, 2]);
    {
        let state = device.lock();
        assert_eq!(state.from_host, [3, 4]);
        assert_eq!((state.read_calls, state.write_calls), (15, 15));
    }
    commands.send(Input::Close).unwrap();
    advance_write.send(Duration::from_secs(30)).unwrap();
    write.join().unwrap();
    drop(stop);
    advance_read.send(Duration::from_secs(30)).unwrap();
    read.join().unwrap();
}

#[test]
fn deferred_bytes_are_packed_between_controls() {
    let device = Device::default();
    device.update(|s| s.stall_write = true);
    let (tx, rx) = unbounded();
    let (_live, alive) = bounded(0);
    for i in 0..100_000 { tx.send(Input::Data(vec![i as u8])).unwrap(); }
    for message in [Input::Break, Input::Data(vec![1]), Input::SetBaud(9600), Input::Data(vec![2])] {
        tx.send(message).unwrap();
    }
    let mut pending = VecDeque::new();
    write_data(&mut *device.port(), &[0], &alive, &rx, &mut pending).unwrap();
    let bytes = pending.capacity() * std::mem::size_of::<Input>() + pending.iter().map(|message| match message {
        Input::Data(data) => data.capacity(),
        _ => 0,
    }).sum::<usize>();
    assert_eq!(pending.len(), 29, "{bytes} bytes");
    let mut result = Vec::new();
    for _ in 0..25 {
        let Some(Input::Data(data)) = pending.pop_front() else { panic!() };
        assert!(data.len() <= CHUNK);
        result.extend(data);
    }
    assert!(result.into_iter().eq((0..100_000).map(|i| i as u8)));
    assert_eq!(pending, [Input::Break, Input::Data(vec![1]), Input::SetBaud(9600), Input::Data(vec![2])]);
    assert!(bytes < 105000);
}

#[test]
fn transfer_receipt_follows_port_write_and_reports_failure() {
    let device = Device::default();
    let connection = start(device.port());
    let transfer = aster_proto::transfer_write::Transfer::new(1);
    let (first, done) = transfer.block();
    connection.input.send(Input::Transfer(vec![5; CHUNK + 1], first)).unwrap();
    done.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(device.lock().from_host.len(), CHUNK + 1);
    let (next, failed) = transfer.block();
    device.update(|s| s.write_failure = true);
    connection.input.send(Input::Transfer(vec![1], next)).unwrap();
    assert_eq!(failed.recv_timeout(WAIT).unwrap(), Err(ErrorKind::BrokenPipe));
}
