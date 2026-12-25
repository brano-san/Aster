use std::io::{self, ErrorKind, Read, Write};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

pub const CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(35);

struct Timed<'a, S, F> {
    now: &'a dyn Fn() -> Instant,
    stream: S,
    timeout: F,
    until: Instant,
}

impl<S, F: Fn(&mut S, Duration) -> io::Result<()>> Timed<'_, S, F> {
    fn prepare(&mut self) -> io::Result<()> {
        let left = self.until.saturating_duration_since((self.now)());
        if left.is_zero() { return Err(ErrorKind::TimedOut.into()); }
        (self.timeout)(&mut self.stream, left)
    }
}

impl<S: Read, F: Fn(&mut S, Duration) -> io::Result<()>> Read for Timed<'_, S, F> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> { self.prepare()?; self.stream.read(data) }
}

impl<S: Write, F: Fn(&mut S, Duration) -> io::Result<()>> Write for Timed<'_, S, F> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> { self.prepare()?; self.stream.write(data) }
    fn flush(&mut self) -> io::Result<()> { self.prepare()?; self.stream.flush() }
}

#[derive(Clone)]
pub struct LaunchSink {
    sender: Sender<String>,
    paused: std::sync::Arc<std::sync::Mutex<bool>>,
}

pub struct LaunchInbox {
    pub messages: mpsc::Receiver<String>,
    paused: std::sync::Arc<std::sync::Mutex<bool>>,
}

pub fn launch_channel() -> (LaunchSink, LaunchInbox) {
    let (sender, messages) = mpsc::channel();
    let paused = std::sync::Arc::new(std::sync::Mutex::new(false));
    (LaunchSink { sender, paused: paused.clone() }, LaunchInbox { messages, paused })
}

impl LaunchInbox {
    pub fn pause(&self, paused: bool) {
        *self.paused.lock().unwrap() = paused;
    }
}

impl LaunchSink {
    fn admit(&self, request: String) -> io::Result<()> {
        let paused = self.paused.lock().unwrap();
        if *paused { return Err(ErrorKind::ConnectionAborted.into()); }
        self.sender.send(request).map_err(io::Error::other)
    }
}

#[derive(Default)]
pub struct Server { queries: Workers, launches: Workers }

impl Server {
    pub fn serve<S: Read + Write + Send + 'static>(&self, stream: S, commands: LaunchSink, queries: Option<QuerySink>,
        wake: std::sync::Arc<dyn Fn() + Send + Sync>, timeout: impl Fn(&mut S, Duration) -> io::Result<()> + Send + 'static) {
        let start = Instant::now();
        let (slot, reserved, limit) = if let Some(slot) = self.queries.acquire() { (slot, false, 60) } else {
            let slot = loop {
                if start.elapsed() >= Duration::from_secs(2) { return; }
                if let Some(slot) = self.launches.acquire() { break slot; }
                std::thread::sleep(Duration::from_millis(5));
            };
            (slot, true, 2)
        };
        let until = start + Duration::from_secs(limit);
        let _ = std::thread::Builder::new().name("aster-instance-client".into()).spawn(move || {
            let _slot = slot;
            let bounded = move |stream: &mut S, left: Duration| timeout(stream, left.min(Duration::from_secs(30)));
            let _ = receive_until(Timed { stream, timeout: bounded, until, now: &Instant::now }, &commands, queries.as_ref(), reserved, &*wake, until);
        });
    }
}

const LIMIT: usize = 1 << 20;
const CLOSING: u8 = 2;

#[derive(Default)]
pub struct Workers(std::sync::Arc<std::sync::atomic::AtomicUsize>);

pub struct Slot(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Workers {
    pub fn acquire(&self) -> Option<Slot> {
        use std::sync::atomic::Ordering;
        let mut count = self.0.load(Ordering::Acquire);
        while count < 8 {
            match self.0.compare_exchange_weak(count, count + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(Slot(self.0.clone())),
                Err(current) => count = current,
            }
        }
        None
    }
}

impl Drop for Slot {
    fn drop(&mut self) { self.0.fetch_sub(1, std::sync::atomic::Ordering::Release); }
}

#[derive(Clone)]
pub struct QuerySink {
    pub sender: Sender<Query>,
    pub is_launch: fn(&str) -> bool,
}

pub struct Query {
    pub request: String,
    pub reply: Sender<Result<String, String>>,
}

const LAUNCH: u32 = 1 << 31;

pub fn forward(stream: &mut (impl Read + Write), message: &str) -> io::Result<()> {
    write_frame(stream, message, LAUNCH)?;
    let mut ack = [0];
    stream.read_exact(&mut ack)?;
    if ack != [1] { return Err(ErrorKind::InvalidData.into()); }
    Ok(())
}

pub fn write_request(writer: &mut impl Write, text: &str) -> io::Result<()> {
    write_frame(writer, text, 0)
}

fn write_frame(writer: &mut impl Write, text: &str, flags: u32) -> io::Result<()> {
    if text.len() > LIMIT { return Err(io::Error::new(ErrorKind::InvalidInput, "instance request too long")); }
    writer.write_all(&[0])?;
    writer.write_all(&(flags | text.len() as u32).to_le_bytes())?;
    writer.write_all(text.as_bytes())?;
    writer.flush()
}

pub fn read_reply_timed<S: Read>(stream: S, timeout: impl Fn(&mut S, Duration) -> io::Result<()>) -> io::Result<String> {
    read_reply_with_clock(stream, Instant::now, timeout)
}

pub fn read_reply_with_clock<S: Read>(stream: S, now: impl Fn() -> Instant, timeout: impl Fn(&mut S, Duration) -> io::Result<()>) -> io::Result<String> {
    read_reply(&mut Timed { stream, timeout, until: now() + CLIENT_READ_TIMEOUT, now: &now })
}

#[derive(Debug)]
pub struct Closing;

impl std::fmt::Display for Closing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("the running instance is closing") }
}

impl std::error::Error for Closing {}

#[derive(Debug)]
pub struct Rejected(String);

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.0) }
}

impl std::error::Error for Rejected {}

pub fn read_reply(reader: &mut impl Read) -> io::Result<String> {
    let mut header = [0; 9];
    reader.read_exact(&mut header)?;
    let length = u64::from_le_bytes(header[1..].try_into().unwrap());
    if length > 64 << 20 || header[0] > CLOSING { return Err(ErrorKind::InvalidData.into()); }
    let mut text = String::new();
    reader.take(length).read_to_string(&mut text)?;
    if text.len() as u64 != length { return Err(io::Error::from(ErrorKind::UnexpectedEof)); }
    match header[0] {
        0 => Ok(text),
        1 => Err(io::Error::other(Rejected(text))),
        CLOSING => Err(io::Error::new(ErrorKind::ConnectionRefused, Closing)),
        _ => Err(io::Error::new(ErrorKind::InvalidData, "invalid instance reply")),
    }
}

fn receive_until(mut stream: impl Read + Write, commands: &LaunchSink, queries: Option<&QuerySink>, reserved: bool, wake: &dyn Fn(), until: Instant) -> io::Result<()> {
    let mut first = [0];
    if stream.read(&mut first)? == 0 { return Ok(()); }
    if first[0] != 0 {
        let mut bytes = first.to_vec();
        stream.take(LIMIT as u64).read_to_end(&mut bytes)?;
        if bytes.len() > LIMIT { return Err(io::Error::new(ErrorKind::InvalidData, "instance request too long")); }
        let text = String::from_utf8(bytes).map_err(io::Error::other)?;
        commands.sender.send(text).map_err(io::Error::other)?;
        wake();
        return Ok(());
    }

    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let header = u32::from_le_bytes(length);
    let length = (header & !LAUNCH) as usize;
    if length > LIMIT { return Err(io::Error::new(ErrorKind::InvalidData, "instance request too long")); }
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes)?;
    let request = String::from_utf8(bytes).map_err(io::Error::other)?;
    if header & LAUNCH != 0 {
        commands.admit(request)?;
        wake();
        stream.write_all(&[1])?;
        return stream.flush();
    }
    let Some(queries) = queries else { return Ok(()) };
    let (reply, result) = mpsc::channel();
    if reserved && !(queries.is_launch)(&request) { return Ok(()); }
    if Instant::now() >= until { return Err(ErrorKind::TimedOut.into()); }
    if queries.sender.send(Query { request, reply }).is_err() { return write_closing(&mut stream); }
    wake();
    let result = result.recv_timeout(until.saturating_duration_since(Instant::now()).min(Duration::from_secs(30))).map_err(io::Error::other)?;
    let status = result.is_err() as u8;
    let text = result.unwrap_or_else(|error| error);
    stream.write_all(&[status])?;
    stream.write_all(&(text.len() as u64).to_le_bytes())?;
    stream.write_all(text.as_bytes())?;
    stream.flush()
}

fn write_closing(stream: &mut impl Write) -> io::Result<()> {
    stream.write_all(&[CLOSING])?;
    stream.write_all(&0u64.to_le_bytes())?;
    stream.flush()
}

#[cfg(test)]
#[path = "../test/instance.rs"]
mod tests;
