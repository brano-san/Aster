use crate::settings::{Flow, Parity, Settings, StopBits};
use crossbeam_channel::{after, bounded, select, unbounded, Receiver, Sender, TryRecvError};
use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::thread;
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_millis(50);
const BREAK_HOLD: Duration = Duration::from_millis(250);
const SLOW_BYTE_DELAY: Duration = Duration::from_millis(2);
const CHUNK: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Data(Vec<u8>),
    Transfer(Vec<u8>, aster_proto::transfer_write::Receipt),
    Break,
    SetBaud(u32),
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriverControl {
    Baud(u32),
    BaudFailed(u32, String),
    BreakFailed(String),
}

pub struct Connection {
    pub output: Receiver<Vec<u8>>,
    pub input: Sender<Input>,
    pub exit: Receiver<u32>,
    pub control: Receiver<DriverControl>,
}

pub trait Port: Read + Write + Send {
    fn set_baud(&mut self, baud: u32) -> io::Result<()>;
    fn send_break(&mut self) -> io::Result<()>;
    fn try_clone_port(&self) -> io::Result<Box<dyn Port>>;
}

struct SerialDevice(Box<dyn serialport::SerialPort>);

impl Read for SerialDevice {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for SerialDevice {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Port for SerialDevice {
    fn set_baud(&mut self, baud: u32) -> io::Result<()> {
        Ok(self.0.set_baud_rate(baud)?)
    }

    fn send_break(&mut self) -> io::Result<()> {
        self.0.set_break()?;
        thread::sleep(BREAK_HOLD);
        Ok(self.0.clear_break()?)
    }

    fn try_clone_port(&self) -> io::Result<Box<dyn Port>> {
        Ok(Box::new(SerialDevice(self.0.try_clone()?)))
    }
}

#[cfg(windows)]
type DeviceHandle = std::os::windows::io::RawHandle;
#[cfg(unix)]
type DeviceHandle = std::os::fd::RawFd;

pub fn open(settings: &Settings, configure: impl FnOnce(DeviceHandle, &Settings) -> io::Result<()>) -> Result<Connection, String> {
    let name = &settings.port;
    if settings.ask_baud {
        return Err("Select a baud rate before opening the serial port.".to_owned());
    }
    if cfg!(windows) && settings.flow == Flow::Xany {
        return Err("XANY flow control is unavailable on this platform.".into());
    }
    if !cfg!(windows) && matches!(settings.parity, Parity::Mark | Parity::Space) {
        return Err("Mark and space parity are unavailable on this platform.".into());
    }
    if !cfg!(windows) && settings.stop_bits == StopBits::OneAndHalf {
        return Err("1.5 stop bits are unavailable on this platform.".into());
    }
    let data_bits = match settings.data_bits {
        5 => serialport::DataBits::Five,
        6 => serialport::DataBits::Six,
        7 => serialport::DataBits::Seven,
        8 => serialport::DataBits::Eight,
        other => {
            return Err(format!(
                "Cannot open {name}: unsupported data bits {other}."
            ))
        }
    };
    let stop_bits = match settings.stop_bits {
        StopBits::One | StopBits::OneAndHalf => serialport::StopBits::One,
        StopBits::Two => serialport::StopBits::Two,
    };
    let parity = match settings.parity {
        Parity::None => serialport::Parity::None,
        Parity::Odd | Parity::Mark | Parity::Space => serialport::Parity::Odd,
        Parity::Even => serialport::Parity::Even,
    };
    let flow = match settings.flow {
        Flow::None => serialport::FlowControl::None,
        Flow::Software | Flow::Xany => serialport::FlowControl::Software,
        Flow::Hardware => serialport::FlowControl::Hardware,
    };
    let port = serialport::new(name.as_str(), settings.baud)
        .data_bits(data_bits)
        .stop_bits(stop_bits)
        .parity(parity)
        .flow_control(flow)
        .timeout(READ_TIMEOUT)
        .open_native()
        .map_err(|error| format!("Cannot open {name}: {error}"))?;
    #[cfg(windows)]
    let handle = std::os::windows::io::AsRawHandle::as_raw_handle(&port);
    #[cfg(unix)]
    let handle = std::os::fd::AsRawFd::as_raw_fd(&port);
    configure(handle, settings).map_err(|error| format!("Cannot open {name}: {error}"))?;
    try_start(Box::new(SerialDevice(Box::new(port))), settings.slow, spawn_worker)
        .map_err(|error| format!("Cannot open {name}: {error}"))
}

pub fn start(port: Box<dyn Port>) -> Connection {
    start_with_mode(port, false)
}

type Worker = Box<dyn FnOnce() + Send>;

fn spawn_worker(name: &str, worker: Worker) -> io::Result<thread::JoinHandle<()>> {
    thread::Builder::new().name(name.to_owned()).spawn(worker)
}

fn start_with_mode(port: Box<dyn Port>, slow: bool) -> Connection {
    try_start(port, slow, spawn_worker).unwrap_or_else(|_| {
        let (exit_tx, exit) = bounded(1);
        let _ = exit_tx.send(1);
        Connection { output: bounded(0).1, input: bounded(0).0, exit, control: bounded(0).1 }
    })
}

fn try_start(mut port: Box<dyn Port>, slow: bool, spawn: impl Fn(&str, Worker) -> io::Result<thread::JoinHandle<()>>) -> io::Result<Connection> {
    let (output_tx, output) = bounded(64);
    let (input, input_rx) = unbounded();
    let (control_tx, control) = unbounded();
    let (exit_tx, exit) = bounded(1);
    let connection = Connection {
        output,
        input,
        exit,
        control,
    };
    let reader_port = port.try_clone_port()?;
    let (stop, reader_stop) = bounded::<()>(0);
    let (alive_tx, alive_rx) = bounded::<()>(0);
    let reader = spawn("serial-reader", Box::new(move || read_loop(reader_port, output_tx, reader_stop, alive_tx)))?;
    spawn("serial-writer", Box::new(move || {
        let code = write_loop(&mut *port, &input_rx, &alive_rx, control_tx, slow);
        drop(stop);
        let _ = reader.join();
        let _ = exit_tx.send(code);
    }))?;
    Ok(connection)
}

fn read_loop(
    mut port: Box<dyn Port>,
    output: Sender<Vec<u8>>,
    stop: Receiver<()>,
    alive: Sender<()>,
) {
    let mut buf = vec![0u8; CHUNK];
    let mut retry = Retry::default();
    while matches!(stop.try_recv(), Err(TryRecvError::Empty)) {
        match port.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                retry = Retry::default();
                crossbeam_channel::select_biased! {
                    recv(stop) -> _ => break,
                    send(output, buf[..n].to_vec()) -> result => if result.is_err() { break; },
                }
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                if !matches!(stop.recv_timeout(retry.delay()), Err(crossbeam_channel::RecvTimeoutError::Timeout)) { break; }
            }
            Err(error) if is_transient(&error) => retry = Retry::default(),
            Err(_) => break,
        }
    }
    drop(alive);
}

fn write_loop(port: &mut dyn Port, input: &Receiver<Input>, alive: &Receiver<()>, control: Sender<DriverControl>, slow: bool) -> u32 {
    let mut deferred = VecDeque::new();
    loop {
        let message = if let Some(message) = deferred.pop_front() {
            if deferred.is_empty() && deferred.capacity() > 64 { deferred.shrink_to_fit(); }
            message
        } else {
            select! {
                recv(input) -> message => match message { Ok(message) => message, Err(_) => return 0 },
                recv(alive) -> _ => return 1,
            }
        };
        match message {
            Input::Transfer(bytes, receipt) => {
                let mut interrupted = receipt.cancelled();
                let mut parts = bytes.chunks(if slow { 1 } else { CHUNK }).peekable();
                while let Some(part) = parts.next() {
                    match write_data(port, part, alive, input, &mut deferred, Some(&receipt)) {
                        Ok(true) => {}
                        Ok(false) => { interrupted = true; break; }
                        Err(code) => {
                            receipt.complete(Err(ErrorKind::BrokenPipe));
                            return code;
                        }
                    }
                    if slow && parts.peek().is_some() {
                        if let Err(code) = pause(SLOW_BYTE_DELAY, alive, input, &mut deferred) { return code; }
                    }
                }
                if interrupted {
                    receipt.complete(Err(ErrorKind::Interrupted));
                } else {
                    receipt.complete(Ok(()));
                    if slow && !bytes.is_empty() {
                        if let Err(code) = pause(SLOW_BYTE_DELAY, alive, input, &mut deferred) { return code; }
                    }
                }
            }
            Input::Data(data) if slow => {
                for byte in data {
                    if let Err(code) = write_data(port, &[byte], alive, input, &mut deferred, None) { return code; }
                    if let Err(code) = pause(SLOW_BYTE_DELAY, alive, input, &mut deferred) { return code; }
                }
            }
            Input::Data(data) => {
                if let Err(code) = write_data(port, &data, alive, input, &mut deferred, None) { return code; }
            }
            Input::Break => {
                if let Err(error) = port.send_break() {
                    let _ = control.send(DriverControl::BreakFailed(error.to_string()));
                }
            }
            Input::SetBaud(baud) => {
                let event = match port.set_baud(baud) {
                    Ok(()) => DriverControl::Baud(baud),
                    Err(error) => DriverControl::BaudFailed(baud, error.to_string()),
                };
                let _ = control.send(event);
            }
            Input::Close => return 0,
        }
    }
}

fn defer(queue: &mut VecDeque<Input>, message: Input) {
    if let Input::Data(bytes) = &message {
        if bytes.is_empty() { return; }
        if let Some(Input::Data(tail)) = queue.back_mut() {
            if tail.len() + bytes.len() <= CHUNK {
                tail.extend_from_slice(bytes);
                return;
            }
        }
    }
    queue.push_back(message);
}

fn pause(delay: Duration, alive: &Receiver<()>, input: &Receiver<Input>, deferred: &mut VecDeque<Input>) -> Result<(), u32> {
    #[cfg(test)]
    let delay = tests::pace(delay);
    let timer = after(delay);
    loop {
        select! {
            recv(timer) -> _ => return Ok(()),
            recv(alive) -> _ => return Err(1),
            recv(input) -> message => match message {
                Ok(Input::Close) | Err(_) => return Err(0),
                Ok(message) => defer(deferred, message),
            }
        }
    }
}

fn write_data(port: &mut dyn Port, mut data: &[u8], alive: &Receiver<()>, input: &Receiver<Input>, deferred: &mut VecDeque<Input>, receipt: Option<&aster_proto::transfer_write::Receipt>) -> Result<bool, u32> {
    let mut retry = Retry::default();
    while !data.is_empty() {
        if receipt.is_some_and(|r| r.cancelled()) { return Ok(false); }
        match port.write(data) {
            Ok(0) => return Err(1),
            Ok(n) => {
                data = &data[n..];
                retry = Retry::default();
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => pause(retry.delay(), alive, input, deferred)?,
            Err(error) if is_transient(&error) => retry = Retry::default(),
            Err(_) => return Err(1),
        }
        if data.is_empty() { break; }
        if matches!(alive.try_recv(), Err(TryRecvError::Disconnected)) { return Err(1); }
        loop {
            match input.try_recv() {
                Ok(Input::Close) | Err(TryRecvError::Disconnected) => return Err(0),
                Ok(message) => defer(deferred, message),
                Err(TryRecvError::Empty) => break,
            }
        }
    }
    Ok(true)
}

#[derive(Default)]
struct Retry(u64);

impl Retry {
    fn delay(&mut self) -> Duration {
        self.0 = (self.0 * 2).clamp(1, 16);
        let delay = Duration::from_millis(self.0);
        #[cfg(test)]
        if let Some(wait) = tests::controlled_retry(delay) { return wait; }
        delay
    }
}

fn is_transient(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::TimedOut | ErrorKind::Interrupted
    )
}

#[cfg(test)]
#[path = "../test/session.rs"]
mod tests;
