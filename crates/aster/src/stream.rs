use aster_core::profile::Stream;
use aster_platform::{ProtectedWriter, Pty, Spawned};
use aster_proto::stream::{Incoming, Outgoing};
use crate::session_output::Display;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

const DRAIN: std::time::Duration = std::time::Duration::from_secs(1);

pub(crate) type Line = Arc<Mutex<Box<dyn Write + Send>>>;

struct Keys {
    line: Line,
    outgoing: Arc<Mutex<Outgoing>>,
    display: Arc<Display>,
}

struct StreamPty {
    inner: Box<dyn Pty>,
    line: std::sync::Weak<Mutex<Box<dyn Write + Send>>>,
    outgoing: std::sync::Weak<Mutex<Outgoing>>,
    display: Arc<Display>,
}

impl Pty for StreamPty {
    fn output_may_stay_open(&self) -> bool { self.inner.output_may_stay_open() }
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
    fn kill(&self) { self.display.stop(); self.inner.kill(); }
    fn pid(&self) -> u32 { self.inner.pid() }
    fn host_session_id(&self) -> Option<u64> { self.inner.host_session_id() }
    fn lost_host_session(&self) -> Option<u64> { self.inner.lost_host_session() }
    fn detach(&self) { self.inner.detach(); }
    fn wait_host_close(&self, timeout: std::time::Duration) -> bool { self.inner.wait_host_close(timeout) }
}

impl Write for Keys {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let (processed, echo) = {
            let mut outgoing = self.outgoing.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
            let mut processed = outgoing.feed(buf);
            let echo = (!processed.echo.is_empty()).then(|| self.display.stage(std::mem::take(&mut processed.echo)));
            (processed, echo)
        };
        if let Some(publish) = echo { publish(); }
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

fn login_failed(display: &Display) {
    let message = aster_core::i18n::tf("Cannot write {file}", &[("file", "PTY")]);
    display.stage(format!("\x1b[31m{message}\x1b[0m\r\n").into_bytes())();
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
    wrap_display(spawned, options, timeout, Arc::default())
}

fn wrap_display(spawned: Spawned, options: aster_proto::stream::StreamOptions, timeout: Option<std::time::Duration>, data_tx: Arc<Display>) -> Spawned {
    let Spawned { pty, mut reader, writer, raw, wait } = spawned;
    let mut line: Line = Arc::new(Mutex::new(writer));
    let mut raw: Line = raw.map_or_else(|| line.clone(), |raw| Arc::new(Mutex::new(raw)));
    let outgoing = Arc::new(Mutex::new(Outgoing::new(&options)));
    let prompt = outgoing.lock().unwrap().prompt();
    if !prompt.is_empty() { data_tx.stage(prompt)(); }
    let (mut incoming, error) = Incoming::new(&options);
    let mut replies = (!options.login.is_empty()).then(|| {
        let error = data_tx.clone();
        let replies = crate::login_writer::connect(&mut line, &mut raw, move || login_failed(&error));
        if !replies.available() { login_failed(&data_tx); }
        replies
    });
    let timestamps = options.timestamps;
    let display = data_tx.clone();
    let input = outgoing.clone();
    let receive = move || {
        if let Some(error) = error {
            if !data_tx.stage(format!("\x1b[31mLogin script: {error}\x1b[0m\r\n").into_bytes())() { return; }
        }
        if let Some(replies) = &mut replies { replies.send(incoming.start(), || login_failed(&data_tx)); }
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
                let publish = {
                    let mut editor = input.lock().unwrap();
                    data_tx.stage(editor.device_output(received.display, aster_vt::character_width))
                };
                if !publish() { return; }
            }
            if let Some(replies) = &mut replies { replies.send(received.reply, || login_failed(&data_tx)); }
        }
    };
    let end = display.clone();
    let started = std::thread::Builder::new().name("aster-stream".into()).spawn(move || {
        receive();
        end.finish();
    });
    if let Err(error) = started {
        display.finish();
        tracing::error!("stream thread: {error}");
    }
    let (drained, finished) = crossbeam_channel::bounded::<()>(0);
    Spawned {
        pty: Box::new(StreamPty { inner: pty, line: Arc::downgrade(&line), outgoing: Arc::downgrade(&outgoing), display: display.clone() }),
        reader: Box::new(display.reader(drained)),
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
