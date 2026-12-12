use aster_core::profile::Stream;
use aster_platform::{ProtectedWriter, Pty, Spawned};
use aster_proto::stream::{Incoming, Outgoing};
use crossbeam_channel::{unbounded, Receiver, Sender};
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

const DRAIN: std::time::Duration = std::time::Duration::from_secs(1);

type Line =Arc<Mutex<Box<dyn Write + Send>>>;

struct Keys {
    line: Line,
    outgoing: Arc<Mutex<Outgoing>>,
    display: Sender<Option<Vec<u8>>>,
}

struct StreamPty {
    inner: Box<dyn Pty>,
    line: std::sync::Weak<Mutex<Box<dyn Write + Send>>>,
    outgoing: std::sync::Weak<Mutex<Outgoing>>,
}

impl Pty for StreamPty {
    fn protected_writer(&self) -> Option<ProtectedWriter> {
        let protected = self.inner.protected_writer();
        if self.inner.host_session_id().is_some() || protected.is_some() { return protected; }
        let line = self.line.upgrade()?;
        let outgoing = self.outgoing.upgrade()?;
        Some(Box::new(move |bytes| {
            let bytes = outgoing.lock().map_err(|_| io::ErrorKind::BrokenPipe)?.protected_input(&bytes);
            let mut writer = line.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
            writer.write_all(&bytes)?;
            writer.flush()
        }))
    }

    fn repaints_on_resize(&self) -> bool { self.inner.repaints_on_resize() }
    fn handover_master(&self) -> Option<std::fs::File> { self.inner.handover_master() }
    fn handover_startup(&self) -> Option<&std::path::Path> { self.inner.handover_startup() }
    fn wake_host_reader(&self) { self.inner.wake_host_reader(); }
    fn host_readable(&self) -> io::Result<bool> { self.inner.host_readable() }
    fn resize(&self, cols: u16, rows: u16) { self.inner.resize(cols, rows); }
    fn force_resize(&self, cols: u16, rows: u16) { self.inner.force_resize(cols, rows); }
    fn kill(&self) { self.inner.kill(); }
    fn pid(&self) -> u32 { self.inner.pid() }
    fn host_session_id(&self) -> Option<u64> { self.inner.host_session_id() }
    fn detach(&self) { self.inner.detach(); }
    fn wait_host_close(&self, timeout: std::time::Duration) -> bool { self.inner.wait_host_close(timeout) }
}

impl Write for Keys {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let processed = {
            let mut outgoing = self.outgoing.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
            let mut processed = outgoing.feed(buf);
            if !processed.echo.is_empty() { let _ = self.display.send(Some(std::mem::take(&mut processed.echo))); }
            processed
        };
        if !processed.send.is_empty() {
            let mut line = self.line.lock().map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
            line.write_all(&processed.send)?;
            line.flush()?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Shown {
    data: Receiver<Option<Vec<u8>>>,
    buf: Vec<u8>,
    at: usize,
    drained: Option<Sender<()>>,
}

impl Read for Shown {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.drained.is_none() || out.is_empty() { return Ok(0); }
        while self.at >= self.buf.len() {
            match self.data.recv().ok().flatten() {
                Some(bytes) => {
                    self.buf = bytes;
                    self.at = 0;
                }
                None => {
                    self.drained = None;
                    return Ok(0);
                }
            }
        }
        let n = out.len().min(self.buf.len() - self.at);
        out[..n].copy_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

fn send_reply(line: &Line, reply: &[u8]) -> bool {
    if reply.is_empty() {
        return true;
    }
    let Ok(mut line) = line.lock() else { return false };
    line.write_all(reply).and_then(|()| line.flush()).is_ok()
}

fn local_timestamp(received: std::time::SystemTime) -> [u16; 4] {
    use aster_platform::Platform;
    #[cfg(windows)]
    use aster_platform_windows::Windows as Native;
    #[cfg(target_os = "linux")]
    use aster_platform_linux::Linux as Native;
    let time = received.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let seconds = time.as_secs();
    let [h, m, s] = Native::local_hms(seconds).unwrap_or([(seconds / 3600 % 24) as u16, (seconds / 60 % 60) as u16, (seconds % 60) as u16]);
    [h, m, s, time.subsec_millis() as u16]
}

pub fn wrap(spawned: Spawned, stream: Option<&Stream>) -> Spawned {
    wrap_with_drain(spawned, stream, Some(DRAIN))
}

pub fn wrap_with_drain(spawned: Spawned, stream: Option<&Stream>, timeout: Option<std::time::Duration>) -> Spawned {
    let options = match stream.map(Stream::options) {
        Some(options) if !options.is_plain() => options,
        _ => return spawned,
    };
    let Spawned { pty, mut reader, writer, raw, wait } = spawned;
    let line: Line = Arc::new(Mutex::new(writer));
    let raw: Line = raw.map_or_else(|| line.clone(), |raw| Arc::new(Mutex::new(raw)));
    let (data_tx, data) = unbounded();
    let outgoing = Arc::new(Mutex::new(Outgoing::new(&options)));
    let prompt = outgoing.lock().unwrap().prompt();
    if !prompt.is_empty() { let _ = data_tx.send(Some(prompt)); }
    let (mut incoming, error) = Incoming::new(&options);
    if let Some(error) = error {
        let _ = data_tx.send(Some(format!("\x1b[31mLogin script: {error}\x1b[0m\r\n").into_bytes()));
    }
    let replies = raw.clone();
    let timestamps = options.timestamps;
    let display = data_tx.clone();
    let input = outgoing.clone();
    let receive = move || {
        if !send_reply(&replies, &incoming.start()) {
            return;
        }
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            let received = if timestamps {
                let received_at = std::time::SystemTime::now();
                incoming.feed_timed(&buf[..n], || local_timestamp(received_at))
            } else { incoming.feed(&buf[..n]) };
            if !received.display.is_empty() {
                let mut editor = input.lock().unwrap();
                if data_tx.send(Some(editor.device_output(received.display, aster_vt::character_width))).is_err() { return; }
            }
            if !send_reply(&replies, &received.reply) {
                return;
            }
        }
    };
    let end = display.clone();
    let started = std::thread::Builder::new().name("aster-stream".into()).spawn(move || {
        let mut receive = receive;
        receive();
        let _ = end.send(None);
    });
    if let Err(error) = started {
        let _ = display.send(None);
        tracing::error!("stream thread: {error}");
    }
    let (drained, finished) = crossbeam_channel::bounded::<()>(0);
    Spawned {
        pty: Box::new(StreamPty { inner: pty, line: Arc::downgrade(&line), outgoing: Arc::downgrade(&outgoing) }),
        reader: Box::new(Shown { data, buf: Vec::new(), at: 0, drained: Some(drained) }),
        writer: Box::new(Keys { line, outgoing, display }),
        raw: Some(Box::new(Locked(raw))),
        wait: Box::new(move || {
            let code = wait();
            if let Some(timeout) = timeout {
                let _ = finished.recv_timeout(timeout);
            } else {
                let _ = finished.recv();
            }
            code
        }),
    }
}

struct Locked(Line);

impl Write for Locked {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut line = self.0.lock().map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        line.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.lock().map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?.flush()
    }
}

#[cfg(test)]
#[path = "../test/stream.rs"]
mod tests;
