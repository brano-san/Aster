use aster_core::profile::Stream;
use aster_platform::{ProtectedWriter, Pty, Spawned};
use aster_proto::stream::{Incoming, Outgoing, StreamOptions};
use crate::session_output::Display;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

const DRAIN: std::time::Duration = std::time::Duration::from_secs(1);

pub(crate) type Line = Arc<Mutex<Box<dyn Write + Send>>>;

struct Keys {
    line: Line,
    outgoing: Arc<Mutex<Outgoing>>,
    display: Option<Arc<Display>>,
    login: Option<(Arc<aster_platform::LoginGate>, std::sync::Weak<dyn Pty>)>,
}

fn typed(pty: &std::sync::Weak<dyn Pty>, login: &Arc<aster_platform::LoginGate>) {
    match pty.upgrade() {
        Some(pty) => pty.typed(login),
        None => login.complete(),
    }
}

struct Duplex {
    stop: Arc<crate::pty_read::Stop>,
    display: Arc<Display>,
}

impl Duplex {
    fn abort(&self) {
        self.stop.cancel();
        self.display.abort();
    }
}

struct StreamPty {
    transfer: Option<aster_platform::TransferWriter>,
    login: Option<Arc<aster_platform::LoginGate>>,
    inner: Arc<dyn Pty>,
    duplex: Option<Duplex>,
    line: std::sync::Weak<Mutex<Box<dyn Write + Send>>>,
    outgoing: std::sync::Weak<Mutex<Outgoing>>,
}

impl Drop for StreamPty {
    fn drop(&mut self) {
        if let Some(duplex) = &self.duplex { duplex.abort(); }
    }
}

impl Pty for StreamPty {
    fn transfer_writer(&self) -> Option<aster_platform::TransferWriter> { self.transfer.clone() }
    fn login_ready(&self) -> bool { self.login.as_ref().is_none_or(|login| login.ready()) && self.inner.login_ready() }
    fn on_login(&self, notify: Box<dyn FnOnce() + Send>) {
        if let Some(login) = &self.login { login.on_ready(notify); }
        else { self.inner.on_login(notify); }
    }
    fn output_may_stay_open(&self) -> bool { self.inner.output_may_stay_open() }
    fn protected_writer(&self) -> Option<ProtectedWriter> {
        let protected = self.inner.protected_writer();
        if self.inner.host_session_id().is_some() || protected.is_some() { return protected; }
        let line = self.line.upgrade()?;
        let outgoing = self.outgoing.upgrade()?;
        let login = self.login.clone();
        let pty = Arc::downgrade(&self.inner);
        Some(Box::new(move |bytes| {
            if let Some(login) = &login { typed(&pty, login); }
            let bytes = outgoing.lock().map_err(|_| io::ErrorKind::BrokenPipe)?.protected_input(&bytes);
            let mut writer = line.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
            writer.write_all(&bytes)?;
            writer.flush()
        }))
    }

    fn repaints_on_resize(&self) -> bool { self.inner.repaints_on_resize() }
    fn handover_master(&self) -> Option<std::fs::File> { self.inner.handover_master() }
    fn handover_startup(&self) -> Option<&std::path::Path> { self.inner.handover_startup() }
    fn host_readable(&self) -> io::Result<bool> {
        if self.duplex.is_some() { Ok(true) } else { self.inner.host_readable() }
    }
    fn wake_host_reader(&self) {
        if let Some(duplex) = &self.duplex { duplex.abort(); } else { self.inner.wake_host_reader(); }
    }
    fn resize(&self, cols: u16, rows: u16) { self.inner.resize(cols, rows); }
    fn force_resize(&self, cols: u16, rows: u16) { self.inner.force_resize(cols, rows); }
    fn kill(&self) {
        if let Some(duplex) = &self.duplex { duplex.display.stop(); }
        self.inner.kill();
    }
    fn pid(&self) -> u32 { self.inner.pid() }
    fn host_session_id(&self) -> Option<u64> { self.inner.host_session_id() }
    fn lost_host_session(&self) -> Option<u64> { self.inner.lost_host_session() }
    fn detach(&self) { self.inner.detach(); }
    fn wait_host_close(&self, timeout: std::time::Duration) -> bool { self.inner.wait_host_close(timeout) }
}

impl Write for Keys {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.login.take_if(|(login, _)| login.ready());
        if let Some((login, pty)) = self.login.as_ref().filter(|_| aster_proto::scripts::is_typed(buf)) { typed(pty, login); }
        let (send, echo) = {
            let mut outgoing = self.outgoing.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
            let (send, echo) = outgoing.feed_echo(buf);
            (send, self.display.as_ref().filter(|_| !echo.is_empty()).map(|display| display.stage_echo(echo)))
        };
        if let Some(publish) = echo { publish(); }
        if !send.is_empty() {
            let mut line = self.line.lock().map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
            line.write_all(&send)?;
            line.flush()?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn watch_login(app: &mut aster_core::app::App, pane: aster_core::panes::PaneId, pty: &dyn Pty, wake: impl FnOnce() + Send + 'static) {
    let Some(done) = app.await_login(pane) else { return };
    pty.on_login(Box::new(move || {
        done.store(true, std::sync::atomic::Ordering::Release);
        wake();
    }));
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

pub enum Prepared {
    Plain,
    WriteOnly(StreamOptions),
    Duplex(StreamOptions, crate::worker::Worker),
}

impl Prepared {
    pub fn new(stream: Option<&Stream>) -> io::Result<Self> {
        let options = stream.map(Stream::options).filter(|options| !options.is_plain());
        let Some(options) = options else { return Ok(Self::Plain) };
        if options.input == aster_proto::input::InputMode::Normal && options.newlines_in == aster_proto::newline::Newlines::Keep
            && !options.hex_output && !options.timestamps && options.login.is_empty() {
            return Ok(Self::WriteOnly(options));
        }
        Ok(Self::Duplex(options, crate::worker::Worker::prepare("aster-stream".into())?))
    }

    pub fn spawn(stream: Option<&Stream>, launch: impl FnOnce() -> Result<Spawned, aster_platform::PlatformError>) -> Result<Spawned, aster_platform::PlatformError> {
        let prepared = Self::new(stream).map_err(|error| aster_platform::PlatformError::new(-1, error.to_string()))?;
        Ok(prepared.attach(launch()?, Some(DRAIN)))
    }

    pub fn wrap(self, spawned: Spawned) -> Spawned { self.attach(spawned, Some(DRAIN)) }

    pub fn attach(self, spawned: Spawned, timeout: Option<std::time::Duration>) -> Spawned {
        match self {
            Self::Plain => spawned,
            Self::WriteOnly(options) => wrap_writer(spawned, &options),
            Self::Duplex(options, worker) => wrap_display(spawned, options, timeout, Arc::default(), worker),
        }
    }
}

fn wrap_writer(spawned: Spawned, options: &StreamOptions) -> Spawned {
    let Spawned { pty, reader, writer, raw, wait } = spawned;
    let line: Line = Arc::new(Mutex::new(writer));
    let raw = raw.unwrap_or_else(|| Box::new(Locked(line.clone())));
    let outgoing = Arc::new(Mutex::new(Outgoing::new(options)));
    let pty = StreamPty {
        transfer: pty.transfer_writer(), login: None, inner: pty.into(), duplex: None,
        line: Arc::downgrade(&line), outgoing: Arc::downgrade(&outgoing),
    };
    Spawned {
        pty: Box::new(pty), reader, wait, raw: Some(raw),
        writer: Box::new(Keys { line, outgoing, display: None, login: None }),
    }
}

fn wrap_display(spawned: Spawned, mut options: StreamOptions, timeout: Option<std::time::Duration>, data_tx: Arc<Display>, worker: crate::worker::Worker) -> Spawned {
    let Spawned { pty, mut reader, writer, raw, wait } = spawned;
    let pty: Arc<dyn Pty> = pty.into();
    let stop = crate::pty_read::Stop::new(&pty);
    let reading = stop.clone();
    let mut line: Line = Arc::new(Mutex::new(writer));
    let mut raw: Line = raw.map_or_else(|| line.clone(), |raw| Arc::new(Mutex::new(raw)));
    let outgoing = Arc::new(Mutex::new(Outgoing::new(&options)));
    let prompt = outgoing.lock().unwrap().prompt();
    if !prompt.is_empty() { data_tx.stage(prompt)(); }
    let (mut script, error) = if options.login.is_empty() { (None, None) } else {
        match aster_proto::scripts::ScriptRunner::new(std::mem::take(&mut options.login)) {
            Ok(script) => (Some(script), None),
            Err(error) => (None, Some(error)),
        }
    };
    let (mut incoming, _) = Incoming::new(&options);
    let login = script.as_ref().map(|_| Arc::<aster_platform::LoginGate>::default());
    let typing = login.clone().map(|login| (login, Arc::downgrade(&pty)));
    let mut transfer = pty.transfer_writer();
    let mut replies = login.clone().map(|login| {
        let error = data_tx.clone();
        let replies = crate::login_writer::connect(&mut line, &mut raw, transfer.clone(), login, move || login_failed(&error));
        if replies.available() { transfer = replies.transfer_writer(); }
        if !replies.available() { login_failed(&data_tx); }
        replies
    });
    let timestamps = options.timestamps;
    let display = data_tx.clone();
    let input = outgoing.clone();
    let stopped = login.clone();
    let receive = move || {
        if let Some(error) = error {
            if !data_tx.stage(format!("\x1b[31mLogin script: {error}\x1b[0m\r\n").into_bytes())() { return; }
        }
        let mut respond = |data: Option<&[u8]>| {
            if stopped.as_ref().is_some_and(|login| login.ready()) { script = None; }
            let (Some(runner), Some(replies)) = (&mut script, &mut replies) else { return };
            let bytes = match data { Some(bytes) => runner.feed(bytes), None => runner.start() };
            let done = runner.done();
            replies.send(bytes, done, || login_failed(&data_tx));
            if done || !replies.available() { script = None; }
        };
        respond(None);
        let mut buf = vec![0u8; 64 * 1024];
        while reading.ready() {
            let n = match reader.read(&mut buf) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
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
                    data_tx.stage_echo(editor.device_echo(received.display, aster_vt::character_width))
                };
                if !publish() { return; }
            }
            respond(Some(&buf[..n]));
        }
    };
    let end = display.clone();
    worker.run(move || {
        receive();
        end.finish();
    });
    let (drained, finished) = crossbeam_channel::bounded::<()>(0);
    Spawned {
        pty: Box::new(StreamPty { transfer, login, duplex: Some(Duplex { stop, display: display.clone() }), inner: pty, line: Arc::downgrade(&line), outgoing: Arc::downgrade(&outgoing) }),
        reader: Box::new(display.reader(drained)),
        writer: Box::new(Keys { line, outgoing, display: Some(display), login: typing }),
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
