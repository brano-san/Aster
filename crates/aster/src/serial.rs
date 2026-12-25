use aster_core::app::SerialControl;
use aster_core::profile::{Profile, Stream};
use aster_platform::{Pty, Spawned};
use aster_serial::session::{self, DriverControl, Input};
use aster_serial::settings::{self, Settings};
use crossbeam_channel::{bounded, select, unbounded, Receiver, Sender};
use std::io::{self, Write};
use crate::session_output::Display;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

#[derive(Default)]
pub struct Scans {
    next: u64,
    pending: std::collections::HashMap<(u64, u64), u64>,
}

impl Scans {
    pub fn start(&mut self, key: (u64, u64)) -> u64 {
        self.next += 1;
        self.pending.insert(key, self.next);
        self.next
    }

    pub fn accept(&mut self, key: (u64, u64), scan: u64) -> bool {
        if self.pending.get(&key) != Some(&scan) { return false; }
        self.pending.remove(&key);
        true
    }

    pub fn cancel(&mut self, key: (u64, u64)) { self.pending.remove(&key); }

    pub fn close_window(&mut self, id: u64) { self.pending.retain(|&(window, _), _| window != id); }
}

struct Keys(Sender<Input>);

impl Write for Keys {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.send(Input::Data(buf.to_vec())).map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Line(Sender<Input>, Arc<AtomicBool>);

impl Pty for Line {
    fn key_sender(&self) -> Option<aster_platform::KeySender> {
        let input = self.0.clone();
        Some(Box::new(move |bytes| input.send(Input::Data(bytes)).map_err(|_| io::ErrorKind::BrokenPipe.into())))
    }

    fn transfer_writer(&self) -> Option<aster_platform::TransferWriter> {
        let input = self.0.clone();
        Some(std::sync::Arc::new(move |bytes, receipt| input.send(Input::Transfer(bytes, receipt)).map_err(|_| io::ErrorKind::BrokenPipe.into())))
    }

    fn resize(&self, _cols: u16, _rows: u16) {}

    fn kill(&self) {
        self.1.store(true, Ordering::Release);
        let _ = self.0.send(Input::Close);
    }

    fn pid(&self) -> u32 {
        0
    }
}

pub struct Serial {
    settings: Settings,
    stream: Option<Stream>,
    input: Option<Sender<Input>>,
    applied_baud: Arc<AtomicU32>,
    can_retry: bool,
    overrun: Arc<AtomicBool>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum KeysAction {
    Write,
    Reconnect,
    Close,
    Ignore,
}

impl Serial {
    pub fn new(spec: &str, stream: Option<Stream>) -> Result<Self, String> {
        let settings = settings::parse(spec).map_err(|e| aster_core::i18n::t(&e).to_owned())?;
        Ok(Self { settings, stream, input: None, applied_baud: Arc::default(), can_retry: false, overrun: Arc::default() })
    }

    pub fn connect(&mut self, connected: impl FnOnce() + Send + 'static, confirmed: impl Fn(u32) + Send + 'static, report: impl Fn(String) + Send + 'static) -> io::Result<Spawned> {
        #[cfg(windows)]
        use aster_platform_windows::serial::configure;
        #[cfg(target_os = "linux")]
        use aster_platform_linux::serial::configure;
        self.connect_with(move |settings| {
            let connection = session::open(settings, configure)?;
            connected();
            Ok(connection)
        }, confirmed, report)
    }

    fn connect_with(&mut self, open: impl FnOnce(&Settings) -> Result<session::Connection, String> + Send + 'static, confirmed: impl Fn(u32) + Send + 'static, report: impl Fn(String) + Send + 'static) -> io::Result<Spawned> {
        let stream = crate::stream::Prepared::new(self.stream.as_ref())?;
        let (input, keys) = unbounded();
        let output = Arc::new(Display::default());
        let (drained, finished) = bounded::<()>(0);
        let settings = self.settings.clone();
        self.applied_baud.store(0, Ordering::Relaxed);
        let applied_baud = self.applied_baud.clone();
        self.input = Some(input.clone());
        self.overrun = Arc::default();
        let overrun = self.overrun.clone();
        let apply = move |baud| {
            applied_baud.store(baud, Ordering::Relaxed);
            confirmed(baud);
        };
        let cancelled = Arc::<AtomicBool>::default();
        let spawned = Spawned {
            pty: Box::new(Line(input.clone(), cancelled.clone())),
            reader: Box::new(output.reader(drained)),
            writer: Box::new(Keys(input)),
            raw: None,
            wait: Box::new(move || {
                if cancelled.load(Ordering::Acquire) {
                    output.finish();
                    return None;
                }
                let code = match open(&settings) {
                    Ok(connection) => {
                        apply(settings.baud);
                        forward(connection, &keys, &output, |event| match event {
                            DriverControl::Baud(baud) => apply(baud),
                            DriverControl::BaudFailed(baud, error) => report(aster_core::i18n::serial_baud_failed(baud, &error)),
                            DriverControl::BreakFailed(error) => report(aster_core::i18n::serial_break_failed(&error)),
                        }, || overrun.store(true, Ordering::Release))
                    }
                    Err(error) => {
                        let message = match error.strip_prefix(&format!("Cannot open {}: ", settings.port)) {
                            Some(detail) => aster_core::i18n::serial_open_failed(&settings.port, detail),
                            None => aster_core::i18n::t(&error).to_owned(),
                        };
                        report(message);
                        Some(1)
                    }
                };
                output.finish();
                let _ = finished.recv();
                code
            }),
        };
        Ok(stream.attach(spawned, None))
    }

    pub fn take_overrun(&self) -> Option<String> {
        self.overrun.swap(false, Ordering::AcqRel).then(|| aster_core::i18n::t("remote output exceeds the size limit").to_owned())
    }

    pub fn disconnected(&mut self, code: Option<u32>) -> bool {
        self.input = None;
        let baud = self.applied_baud.load(Ordering::Relaxed);
        if baud != 0 {
            self.settings.baud = baud;
            self.can_retry = true;
        }
        code != Some(0) && self.can_retry
    }

    pub fn keys(&self, bytes: &[u8]) -> KeysAction {
        if self.input.is_some() {
            return KeysAction::Write;
        }
        match bytes {
            b"\r" | b"\n" | b"\r\n" => KeysAction::Reconnect,
            b"\x1b" => KeysAction::Close,
            _ => KeysAction::Ignore,
        }
    }

    pub fn control(&mut self, control: SerialControl) -> Option<crate::session_writer::Out> {
        let message = match control {
            SerialControl::Baud(baud) => {
                if self.input.is_none() {
                    self.settings.baud = baud;
                }
                Input::SetBaud(baud)
            }
            SerialControl::Break => Input::Break,
        };
        Some(crate::session_writer::Out::SerialControl(self.input.clone()?, message))
    }
}

fn forward(connection: session::Connection, keys: &Receiver<Input>, output: &Display, control: impl Fn(DriverControl), overrun: impl FnOnce()) -> Option<u32> {
    let mut events = connection.control;
    let mut failure = None;
    loop {
        select! {
            recv(keys) -> message => {
                let message = message.unwrap_or(Input::Close);
                let close = message == Input::Close;
                let _ = connection.input.send(message);
                if close {
                    break;
                }
            },
            recv(connection.output) -> result => match result {
                Ok(bytes) => {
                    if let Err(error) = output.try_append(&bytes) {
                        failure = Some(error.kind());
                        let _ = connection.input.send(Input::Close);
                        break;
                    }
                }
                Err(_) => break,
            },
            recv(events) -> event => match event {
                Ok(event) => control(event),
                Err(_) => events = crossbeam_channel::never(),
            }
        }
    }
    let code = connection.exit.recv().ok();
    if failure.is_none() {
        for bytes in connection.output.try_iter() {
            if let Err(error) = output.try_append(&bytes) {
                failure = Some(error.kind());
                break;
            }
        }
    }
    for event in events.try_iter() {
        control(event);
    }
    if failure == Some(io::ErrorKind::WouldBlock) {
        overrun();
        return Some(1);
    }
    code
}

pub fn prepare_retry_prompt(app: &mut aster_core::app::App, pane: aster_core::panes::PaneId) {
    app.prepare_serial_retry(pane);
    if let Some(terminal) = app.terminal(pane) {
        let notice = aster_core::i18n::serial_disconnected();
        terminal.lock().feed(format!("\r\n\x1b[0;2m{notice}\x1b[0m\r\n").as_bytes());
    }
}

#[cfg(windows)]
pub use settings::ports;

#[cfg(target_os = "linux")]
pub fn ports() -> io::Result<Vec<settings::PortInfo>> {
    let mut ports: Vec<_> = aster_platform_linux::serial_ports::enumerate()?.into_iter()
        .map(|(name, description)| settings::PortInfo { name, description }).collect();
    settings::sort_ports(&mut ports);
    Ok(ports)
}

pub fn profiles(result: io::Result<Vec<settings::PortInfo>>) -> Vec<Profile> {
    let ports = match result {
        Ok(ports) => ports,
        Err(error) => {
            tracing::warn!("serial port discovery: {error}");
            return Vec::new();
        }
    };
    ports.into_iter()
        .map(|port| {
            let spec = settings::format(&Settings { port: port.name.clone(), ..Settings::default() });
            let name = if port.description.is_empty() { format!("Serial: {}", port.name) } else { format!("Serial: {} ({})", port.name, port.description) };
            let mut profile = Profile::new(&format!("serial:{}", port.name), &name, "", &[]);
            profile.serial = Some(spec);
            profile.icon = Some("serial".into());
            profile
        })
        .collect()
}

#[cfg(test)]
#[path = "../test/serial.rs"]
mod tests;
