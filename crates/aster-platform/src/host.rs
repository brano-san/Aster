use crate::{PlatformError, Pty, SpawnRequest, Spawned};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use client_io::{write_blocks, status, Commands, Keys};

#[path = "host_client.rs"]
mod client_io;
#[path = "host_input.rs"]
mod input;
use std::sync::{Arc, Mutex};

#[path = "persistent_host.rs"]
pub mod persistent;

pub const HELLO: u8 = 0;
pub const SPAWN: u8 = 1;
pub const READY: u8 = 2;
pub const DATA: u8 = 3;
pub const RESIZE: u8 = 4;
pub const KILL: u8 = 5;
pub const EXIT: u8 = 6;
pub const ERROR: u8 = 7;

const MAX_FRAME: usize = 16 * 1024 * 1024;
pub const PROTOCOL_VERSION: u8 = 1;

pub type Reader = Box<dyn Read + Send>;
pub type Writer = Box<dyn Write + Send>;

pub fn write_frame(w: &mut dyn Write, kind: u8, payload: &[u8]) -> io::Result<()> {
    FrameWriter::new(w).send(kind, payload)
}

struct FrameWriter<W> {
    output: W,
    frame: Vec<u8>,
}

impl<W: Write> FrameWriter<W> {
    fn new(output: W) -> Self { Self { output, frame: Vec::new() } }

    fn send(&mut self, kind: u8, payload: &[u8]) -> io::Result<()> {
        if payload.len() > MAX_FRAME {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
        }
        let mut temporary = Vec::new();
        let frame = if payload.len() <= 65536 && matches!(kind, DATA | persistent::RAW_DATA) { &mut self.frame } else { &mut temporary };
        frame.clear();
        if frame.capacity() < 6 + payload.len() {
            #[cfg(test)]
            tests::PACK_ALLOCATIONS.with(|n| n.set(n.get() + 1));
            frame.reserve_exact((6 + payload.len()).max(frame.capacity().saturating_mul(2).min(65542)));
        }
        frame.push(kind);
        frame.extend_from_slice(&(1 + payload.len() as u32).to_le_bytes());
        frame.push(PROTOCOL_VERSION);
        frame.extend_from_slice(payload);
        self.output.write_all(frame)?;
        self.output.flush()
    }
}

fn streaming_reader<R: Read>(reader: R) -> io::BufReader<R> {
    io::BufReader::with_capacity(16 * 1024, reader)
}

pub fn read_frame(r: &mut dyn Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let Some((kind, size)) = read_header(r)? else { return Ok(None) };
    Ok(Some((kind, read_payload(r, size)?)))
}

fn read_header(r: &mut dyn Read) -> io::Result<Option<(u8, usize)>> {
    let mut head = [0u8; 5];
    let mut got = 0;
    while got < head.len() {
        let n = r.read(&mut head[got..])?;
        if n == 0 {
            return if got == 0 { Ok(None) } else { Err(io::ErrorKind::UnexpectedEof.into()) };
        }
        got += n;
    }
    let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_FRAME + 1 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    if len == 0 { return Err(io::Error::new(io::ErrorKind::Unsupported, "unversioned terminal host")); }
    let mut version = [0];
    r.read_exact(&mut version)?;
    if version[0] != PROTOCOL_VERSION { return Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported terminal host version")); }
    Ok(Some((head[0], len - 1)))
}

fn read_payload(r: &mut dyn Read, size: usize) -> io::Result<Vec<u8>> {
    let mut payload = vec![0u8; size];
    r.read_exact(&mut payload)?;
    Ok(payload)
}

fn put(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

fn take(input: &mut &[u8]) -> Option<String> {
    let len = u32::from_le_bytes(input.get(..4)?.try_into().ok()?) as usize;
    let text = input.get(4..4 + len)?;
    let value = String::from_utf8(text.to_vec()).ok()?;
    *input = &input[4 + len..];
    Some(value)
}

fn put_env<'a>(out: &mut Vec<u8>, values: impl ExactSizeIterator<Item = (&'a String, &'a String)>) {
    out.extend_from_slice(&(values.len() as u32).to_le_bytes());
    for (key, value) in values {
        put(out, key);
        put(out, value);
    }
}

fn checked_request(req: &SpawnRequest) -> io::Result<Vec<u8>> {
    if req.cwd.as_ref().is_some_and(|path| path.to_str().is_none()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "terminal host requires a UTF-8 working directory"));
    }
    Ok(encode_request(req))
}

pub fn encode_request(req: &SpawnRequest) -> Vec<u8> {
    let mut out = Vec::new();
    put(&mut out, &req.command);
    out.extend_from_slice(&(req.args.len() as u32).to_le_bytes());
    for a in &req.args {
        put(&mut out, a);
    }
    put(&mut out, &req.cwd.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
    put_env(&mut out, req.env.iter().map(|(key, value)| (key, value)));
    out.extend_from_slice(&req.cols.to_le_bytes());
    out.extend_from_slice(&req.rows.to_le_bytes());
    if req.system_console { out.push(0x80); }
    if let Some(environment) = &req.local_environment {
        out.push(u8::from(environment.refresh) | (u8::from(environment.set_comspec) << 1) | (u8::from(environment.disable_shell_integration) << 2));
        put_env(&mut out, environment.global.iter());
        put_env(&mut out, environment.profile.iter());
    }
    out
}

pub fn decode_request(mut input: &[u8]) -> Option<SpawnRequest> {
    let input = &mut input;
    let count = |input: &mut &[u8]| -> Option<usize> {
        let n = u32::from_le_bytes(input.get(..4)?.try_into().ok()?) as usize;
        *input = &input[4..];
        Some(n)
    };
    let command = take(input)?;
    let args = (0..count(input)?).map(|_| take(input)).collect::<Option<Vec<_>>>()?;
    let cwd = take(input)?;
    let env = (0..count(input)?).map(|_| Some((take(input)?, take(input)?))).collect::<Option<Vec<_>>>()?;
    let cols = u16::from_le_bytes(input.get(..2)?.try_into().ok()?);
    let rows = u16::from_le_bytes(input.get(2..4)?.try_into().ok()?);
    let mut extra = input.get(4..)?;
    let system_console = extra.first() == Some(&0x80);
    if system_console { extra = &extra[1..]; }
    let local_environment = match extra.split_first() {
        None => None,
        Some((&flags, rest)) if flags <= 7 => {
            extra = rest;
            let global = (0..count(&mut extra)?).map(|_| Some((take(&mut extra)?, take(&mut extra)?))).collect::<Option<_>>()?;
            let profile = (0..count(&mut extra)?).map(|_| Some((take(&mut extra)?, take(&mut extra)?))).collect::<Option<_>>()?;
            if !extra.is_empty() { return None; }
            Some(Box::new(aster_core::environment::LocalEnvironment { global, profile, refresh: flags & 1 != 0, set_comspec: flags & 2 != 0, disable_shell_integration: flags & 4 != 0 }))
        }
        _ => return None,
    };
    Some(SpawnRequest { system_console, command, args, cwd: (!cwd.is_empty()).then(|| PathBuf::from(cwd)), env, local_environment, cols, rows })
}

type Shared = Arc<Mutex<FrameWriter<Writer>>>;

fn send(writer: &Shared, kind: u8, payload: &[u8]) -> io::Result<()> {
    let mut w = writer.lock().map_err(|_| io::Error::other("writer poisoned"))?;
    w.send(kind, payload)
}

struct Output {
    rx: Receiver<Vec<u8>>,
    cursor: crate::chunk_reader::Cursor,
}

pub fn read_output(reader: &mut dyn crate::OutputReader, buffer: &mut Vec<u8>) -> io::Result<usize> {
    if let Some(output) = (reader as &mut dyn std::any::Any).downcast_mut::<Output>() {
        return Ok(output.cursor.batch(buffer, || output.rx.recv().ok(), || output.rx.try_recv().ok()));
    }
    buffer.resize(64 << 10, 0);
    reader.read(buffer)
}

impl Read for Output {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        Ok(self.cursor.read(out, || self.rx.recv().ok()))
    }
}

struct Remote {
    writer: Commands,
    pid: u32,
}

impl Pty for Remote {
    fn repaints_on_resize(&self) -> bool { cfg!(windows) }

    fn resize(&self, cols: u16, rows: u16) {
        let _ = self.writer.resize(RESIZE, cols, rows);
    }

    fn kill(&self) {
        let _ = self.writer.send((KILL, Vec::new()));
    }

    fn pid(&self) -> u32 {
        self.pid
    }
}

pub fn client(reader: Reader, writer: Writer, token: &str, req: &SpawnRequest) -> Result<Spawned, PlatformError> {
    client_with_ready(reader, writer, token, req, || {})
}

pub fn client_with_ready(mut reader: Reader, mut writer: Writer, token: &str, req: &SpawnRequest, ready: impl FnOnce()) -> Result<Spawned, PlatformError> {
    let fail = |e: io::Error| PlatformError::new(-1, format!("the terminal host is not responding: {e}"));
    let request = checked_request(req).map_err(|error| PlatformError::new(-1, error.to_string()))?;
    write_frame(&mut *writer, HELLO, token.as_bytes()).map_err(fail)?;
    write_frame(&mut *writer, SPAWN, &request).map_err(fail)?;
    let pid = match read_frame(&mut *reader).map_err(fail)? {
        Some((READY, payload)) => status(&payload).map_err(fail)?,
        Some((ERROR, payload)) => return Err(PlatformError::new(-1, String::from_utf8_lossy(&payload).into_owned())),
        _ => return Err(PlatformError::new(-1, "the terminal host closed the connection")),
    };
    ready();
    let writer = Commands::start("aster-host-client-write", writer, || {}).map_err(fail)?;
    let (out_tx, out_rx) = std::sync::mpsc::sync_channel(64);
    let (exit_tx, exit_rx) = channel();
    std::thread::Builder::new()
        .name("aster-host-client".into())
        .spawn(move || {
            let mut code = None;
            let mut reader = streaming_reader(reader);
            while let Ok(Some((kind, payload))) = read_frame(&mut reader) {
                match kind {
                    DATA => {
                        if out_tx.send(payload).is_err() {
                            break;
                        }
                    }
                    EXIT => {
                        code = status(&payload).ok().filter(|c| *c != u32::MAX);
                        break;
                    }
                    _ => break,
                }
            }
            drop(out_tx);
            let _ = exit_tx.send(code);
        })
        .map_err(|e| PlatformError::new(-1, e.to_string()))?;
    Ok(Spawned {
        pty: Box::new(Remote { writer: writer.clone(), pid }),
        reader: Box::new(Output { rx: out_rx, cursor: Default::default() }),
        writer: Box::new(Keys(writer, DATA)),
        raw: None,
        wait: Box::new(move || exit_rx.recv().ok().flatten()),
    })
}

#[derive(Clone)]
struct HostedChild {
    pty: Arc<dyn Pty>,
    stopped: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for HostedChild {
    fn drop(&mut self) {
        if !self.stopped.swap(true, std::sync::atomic::Ordering::AcqRel) { self.pty.kill(); }
    }
}

pub fn serve(mut reader: Reader, writer: Writer, token: &str, spawn: &dyn Fn(&SpawnRequest) -> Result<Spawned, PlatformError>) -> io::Result<()> {
    let writer: Shared = Arc::new(Mutex::new(FrameWriter::new(writer)));
    match read_frame(&mut *reader)? {
        Some((HELLO, given)) if given == token.as_bytes() => {}
        _ => return Err(io::Error::new(io::ErrorKind::PermissionDenied, "wrong host token")),
    }
    let req = match read_frame(&mut *reader)? {
        Some((SPAWN, payload)) => decode_request(&payload).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad spawn request"))?,
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "expected a spawn request")),
    };
    let Spawned { pty, reader: mut child_out, writer: mut child_in, wait, .. } = match spawn(&req) {
        Ok(s) => s,
        Err(e) => {
            send(&writer, ERROR, e.message.as_bytes())?;
            return Ok(());
        }
    };
    let child = HostedChild { pty: Arc::from(pty), stopped: Arc::default() };
    let pty = &child.pty;
    send(&writer, READY, &pty.pid().to_le_bytes())?;
    let pump = writer.clone();
    let (drained, drained_rx) = channel::<()>();
    std::thread::Builder::new().name("aster-host-output".into()).spawn(move || {
        let _drained = drained;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match child_out.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if send(&pump, DATA, &buf[..n]).is_err() {
                        break;
                    }
                }
            }
        }
    })?;
    let ender = writer.clone();
    std::thread::Builder::new().name("aster-host-wait".into()).spawn(move || {
        let code = wait();
        let _ = drained_rx.recv_timeout(std::time::Duration::from_secs(2));
        let _ = send(&ender, EXIT, &code.unwrap_or(u32::MAX).to_le_bytes());
    })?;
    let (queue, inputs) = input::channel::<Vec<u8>>(16);
    let running = child.clone();
    let input = std::thread::Builder::new().name("aster-host-input".into()).spawn(move || {
        for (bytes, _credit) in &inputs.messages {
            if running.stopped.load(std::sync::atomic::Ordering::Acquire) { break; }
            if write_blocks(&mut child_in, &bytes, || running.stopped.load(std::sync::atomic::Ordering::Acquire)).is_err() { break; }
        }
        drop(running);
    })?;
    let mut invalid_control = false;
    let mut reader = streaming_reader(reader);
    while let Ok(Some((kind, size))) = read_header(&mut reader) {
        if kind == DATA {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            let Ok(credit) = queue.reserve(size, deadline, || child.stopped.load(std::sync::atomic::Ordering::Acquire)) else { break };
            let Ok(payload) = read_payload(&mut reader, size) else { break };
            if queue.send(payload, credit).is_err() { break; }
        } else if kind == RESIZE && size == 4 {
            let mut payload = [0; 4];
            if reader.read_exact(&mut payload).is_err() { break; }
            pty.resize(u16::from_le_bytes([payload[0], payload[1]]), u16::from_le_bytes([payload[2], payload[3]]));
        } else {
            invalid_control = kind != KILL || size != 0;
            break;
        }
    }
    drop(child);
    drop(queue);
    input.join().map_err(|_| io::Error::other("host input failed"))?;
    if invalid_control { return Err(io::ErrorKind::InvalidData.into()); }
    Ok(())
}

#[cfg(test)]
#[path = "../test/host.rs"]
mod tests;
