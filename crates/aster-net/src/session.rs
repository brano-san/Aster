use aster_proto::address::{Address, Protocol};
use aster_proto::input::{InputMode, InputProcessor};
use aster_proto::newline::{NewlineConverter, Newlines};
use aster_proto::telnet::{Telnet, TelnetEvent};
use crossbeam_channel::{bounded, select, unbounded, Receiver, Sender};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const CHUNK: usize = 16 * 1024;
const QUEUE_BLOCKS: usize = 64;
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferMode { Data, Processed, Raw }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Write(TransferMode, Vec<u8>, aster_proto::transfer_write::Receipt),
    Data(Vec<u8>),
    Processed(Vec<u8>),
    Raw(Vec<u8>),
    Transfer(Vec<u8>, aster_proto::transfer_write::Receipt),
    Resize(u16, u16),
    Close,
}

#[derive(Default)]
struct ShutdownSignal {
    requested: AtomicBool,
    dial: Arc<crate::connect::Cancel>,
    socket: OnceLock<Weak<TcpStream>>,
}

struct Endpoint {
    tx: Sender<Input>,
    stop: Arc<ShutdownSignal>,
}

impl Endpoint {
    fn close(&self) {
        self.stop.requested.store(true, Ordering::SeqCst);
        self.stop.dial.close();
        if let Some(socket) = self.stop.socket.get().and_then(Weak::upgrade) {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) { self.close(); }
}

#[derive(Clone)]
pub struct InputSender(Arc<Endpoint>);

impl From<Sender<Input>> for InputSender {
    fn from(tx: Sender<Input>) -> Self { Self(Arc::new(Endpoint { tx, stop: Arc::default() })) }
}

impl InputSender {
    pub fn send(&self, input: Input) -> Result<(), crossbeam_channel::SendError<Input>> {
        let close = input == Input::Close;
        if close { self.0.stop.requested.store(true, Ordering::SeqCst); }
        let result = self.0.tx.send(input);
        if close { self.0.close(); }
        result
    }
}

pub struct Connection {
    pub output: Receiver<Vec<u8>>,
    pub input: InputSender,
    pub exit: Receiver<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub term: String,
    pub cols: u16,
    pub rows: u16,
    pub echo: bool,
}

struct Shared {
    protocol: Protocol,
    telnet: Mutex<Telnet>,
    remote_echo: AtomicBool,
    echo: bool,
    output: Sender<Vec<u8>>,
    stop: Arc<ShutdownSignal>,
    closing: AtomicBool,
    describe: fn(&str) -> String,
}

impl Shared {
    fn fail(&self, lead: &str, message: &str) {
        let _ = self.output.try_send(format!("{lead}{}\r\n", (self.describe)(message)).into_bytes());
    }

    fn enqueue(&self, queue: &Sender<Vec<u8>>, mut data: Vec<u8>) -> bool {
        while !self.closing.load(Ordering::Acquire) && !self.stop.requested.load(Ordering::Acquire) {
            match queue.send_timeout(data, Duration::from_millis(50)) {
                Ok(()) => return true,
                Err(crossbeam_channel::SendTimeoutError::Disconnected(_)) => return false,
                Err(crossbeam_channel::SendTimeoutError::Timeout(pending)) => data = pending,
            }
        }
        false
    }
}

pub fn open(address: Address, options: Options) -> Connection {
    open_with(address, options, str::to_owned, || {})
}

pub fn open_with(address: Address, options: Options, describe: fn(&str) -> String, connected: impl FnOnce() + Send + 'static) -> Connection {
    open_with_reader(address, options, describe, connected, |read| thread::Builder::new().name("net-reader".to_owned()).spawn(read))
}

type Reader = Box<dyn FnOnce() -> u32 + Send>;

fn open_with_reader(address: Address, options: Options, describe: fn(&str) -> String, connected: impl FnOnce() + Send + 'static, spawn: impl FnOnce(Reader) -> std::io::Result<thread::JoinHandle<u32>> + Send + 'static) -> Connection {
    let (output_tx, output) = bounded(QUEUE_BLOCKS);
    let (input, input_rx) = unbounded();
    let input = InputSender::from(input);
    let stop = input.0.stop.clone();
    let (exit_tx, exit) = bounded(1);
    let fallback = exit_tx.clone();
    let spawned = thread::Builder::new().name("net-session".to_owned()).spawn(move || {
        let shared = Arc::new(Shared {
            protocol: address.protocol,
            telnet: Mutex::new(Telnet::new(&options.term, options.cols, options.rows).with_deferred_window()),
            remote_echo: AtomicBool::new(false),
            echo: options.echo,
            output: output_tx,
            stop: stop.clone(),
            closing: AtomicBool::new(false),
            describe,
        });
        let code = match crate::connect::connect(address.host.clone(), address.port, stop.dial.clone(), CONNECT_TIMEOUT) {
            Ok(stream) => {
                let stream = Arc::new(stream);
                let _ = stream.set_nodelay(true);
                let _ = stop.socket.set(Arc::downgrade(&stream));
                if stop.requested.load(Ordering::SeqCst) {
                    0
                } else {
                    let code = run(&stream, &shared, &input_rx, spawn, connected);
                    if stop.requested.load(Ordering::SeqCst) { 0 } else { code }
                }
            }
            Err(_) if stop.requested.load(Ordering::SeqCst) => 0,
            Err(error) => {
                shared.fail("", &format!("Cannot connect to {}: {error}", address.authority()));
                1
            }
        };
        drop(shared);
        let _ = exit_tx.send(code);
    });
    if spawned.is_err() {
        let _ = fallback.send(1);
    }
    Connection { output, input, exit }
}

fn run(stream: &TcpStream, shared: &Arc<Shared>, input: &Receiver<Input>, spawn: impl FnOnce(Reader) -> std::io::Result<thread::JoinHandle<u32>>, connected: impl FnOnce()) -> u32 {
    let mut reader = match stream.try_clone() {
        Ok(reader) => reader,
        Err(error) => {
            shared.fail("", &format!("Cannot use the connection: {error}"));
            return 1;
        }
    };
    if let Err(error) = reader.set_read_timeout(Some(Duration::from_secs(1))).and_then(|_| stream.set_write_timeout(Some(WRITE_TIMEOUT))) {
        shared.fail("", &format!("Cannot use the connection: {error}"));
        return 1;
    }
    let (wire_tx, wire) = bounded::<Vec<u8>>(QUEUE_BLOCKS);
    let (alive_tx, alive) = bounded::<()>(0);
    let reading = shared.clone();
    let reader = spawn(Box::new(move || {
        let code = read_loop(&mut reader, &reading, &wire_tx);
        reading.closing.store(true, Ordering::Release);
        drop(alive_tx);
        code
    }));
    let reader = match reader {
        Ok(reader) => reader,
        Err(error) => {
            shared.fail("", &format!("Cannot use the connection: {error}"));
            return 1;
        }
    };
    if !shared.stop.requested.load(Ordering::SeqCst) { connected(); }
    let mut writer = stream;
    let written = write_loop(&mut writer, shared, input, &wire, &alive);
    shared.closing.store(true, Ordering::Release);
    let _ = writer.shutdown(Shutdown::Both);
    let read = reader.join().unwrap_or(1);
    written.unwrap_or(read)
}

fn read_loop(stream: &mut TcpStream, shared: &Shared, wire: &Sender<Vec<u8>>) -> u32 {
    let mut buf = vec![0u8; CHUNK];
    loop {
        if shared.closing.load(Ordering::Acquire) { return 0; }
        let n = match stream.read(&mut buf) {
            Ok(0) => return 0,
            Ok(n) => n,
            Err(error) if matches!(error.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(error) if matches!(error.kind(), ErrorKind::ConnectionAborted | ErrorKind::NotConnected) => return 0,
            Err(error) => {
                shared.fail("\r\n", &format!("Connection lost: {error}"));
                return 1;
            }
        };
        let bytes = &buf[..n];
        if shared.protocol == Protocol::Raw {
            if !shared.enqueue(&shared.output, bytes.to_vec()) { return 0; }
            continue;
        }
        let events = match shared.telnet.lock() {
            Ok(mut telnet) => telnet.receive(bytes),
            Err(_) => return 1,
        };
        for event in &events {
            if let TelnetEvent::RemoteEcho(on) = event {
                shared.remote_echo.store(*on, Ordering::SeqCst);
            }
        }
        for event in events {
            match event {
                TelnetEvent::Data(data) => {
                    if !shared.enqueue(&shared.output, data) { return 0; }
                }
                TelnetEvent::Send(reply) => {
                    if !shared.enqueue(wire, reply) { return 0; }
                }
                TelnetEvent::RemoteEcho(_) => {}
            }
        }
    }
}

fn write_loop<W: Write>(stream: &mut W, shared: &Shared, input: &Receiver<Input>, wire: &Receiver<Vec<u8>>, alive: &Receiver<()>) -> Option<u32> {
    let mut echo = InputProcessor::new(InputMode::LocalEcho);
    let mut enter = NewlineConverter::new(Newlines::CrLf);
    let telnet = shared.protocol == Protocol::Telnet;
    let send = |stream: &mut W, bytes: &[u8]| {
        let sent = stream.write_all(bytes).and_then(|()| stream.flush());
        if let Err(error) = &sent {
            shared.fail("\r\n", &format!("Connection lost: {error}"));
        }
        sent.is_ok()
    };
    loop {
        select! {
            recv(input) -> message => match message {
                Ok(Input::Resize(cols, rows)) => {
                    let packet = shared.telnet.lock().ok().and_then(|mut t| t.resize(cols, rows));
                    if let Some(packet) = packet.filter(|_| telnet) {
                        if !send(stream, &packet) {
                            return Some(1);
                        }
                    }
                }
                Ok(Input::Close) | Err(_) => return Some(0),
                Ok(message) => {
                    let (mode, keys, receipt) = match message {
                        Input::Data(bytes) => (TransferMode::Data, bytes, None),
                        Input::Processed(bytes) => (TransferMode::Processed, bytes, None),
                        Input::Raw(bytes) => (TransferMode::Raw, bytes, None),
                        Input::Transfer(bytes, receipt) => (TransferMode::Raw, bytes, Some(receipt)),
                        Input::Write(mode, bytes, receipt) => (mode, bytes, Some(receipt)),
                        Input::Resize(..) | Input::Close => unreachable!(),
                    };
                    if receipt.as_ref().is_some_and(|r| r.cancelled()) {
                        receipt.unwrap().complete(Err(ErrorKind::Interrupted));
                        continue;
                    }
                    if mode != TransferMode::Raw && shared.echo && !shared.remote_echo.load(Ordering::SeqCst) {
                        let shown = echo.echo_only(&keys);
                        if !shown.is_empty() && !shared.enqueue(&shared.output, shown) { return None; }
                    }
                    let mut bytes = if mode == TransferMode::Data { enter.convert_owned(keys) } else {
                        if !keys.is_empty() { enter = NewlineConverter::new(Newlines::CrLf); }
                        keys
                    };
                    if telnet { bytes = Telnet::escape_owned(bytes); }
                    let ok = send(stream, &bytes);
                    if let Some(receipt) = receipt {
                        receipt.complete(if ok { Ok(()) } else { Err(ErrorKind::BrokenPipe) });
                    }
                    if !ok { return Some(1); }
                }
            },
            recv(wire) -> reply => match reply {
                Ok(reply) => {
                    let reply = match shared.telnet.lock() {
                        Ok(mut telnet) => telnet.outgoing_reply(reply),
                        Err(_) => return Some(1),
                    };
                    if !send(stream, &reply) {
                        return Some(1);
                    }
                }
                Err(_) => return None,
            },
            recv(alive) -> _ => return None,
        }
    }
}

#[cfg(test)]
#[path = "../test/session.rs"]
mod tests;
