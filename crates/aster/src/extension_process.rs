use aster_core::extensions::{Action, Installed, Profile};
use aster_ext::{Message, Notification, Request, Response, RpcError, decode_message, encode_notification, encode_request, encode_response};
use aster_platform::{child_pipe::{Pipe, Sink, Worker}, Platform};
use crossbeam_channel::{Receiver, Sender, bounded, select};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(25);
const MAX_LINE: u64 = 1024 * 1024;

pub enum Update {
    Ready(Vec<Profile>),
    Failed(String),
    Actions(crate::extension_actions::Source),
}

const CAPACITY: usize = 64;
const COMMAND_RESERVE: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandError { Busy, Stopped, Permission, Missing }

impl CommandError {
    pub fn message(self) -> String {
        use aster_core::i18n::{t, tf};
        let reason = match self {
            Self::Busy => format!("{} ({CAPACITY}/{CAPACITY})", t("Try again")),
            Self::Stopped => t("Stopped").to_owned(),
            Self::Permission => t("Permission required").to_owned(),
            Self::Missing => t("Extension is no longer installed").to_owned(),
        };
        tf("Extension operation failed: {error}", &[("error", &reason)])
    }
}

type Failure = Box<dyn FnOnce() + Send>;

const PIPE_BUDGET: usize = 4 << 20;
type Bytes = Arc<std::sync::atomic::AtomicUsize>;

struct Incoming {
    line: String,
    _credit: crate::byte_credit::Credit,
}

impl Incoming {
    fn new(line: String, bytes: &Bytes) -> Result<Self, String> {
        let credit = crate::byte_credit::Credit::reserve(bytes, line.capacity(), PIPE_BUDGET).ok_or("Extension input queue is full")?;
        Ok(Self { line, _credit: credit })
    }
}

struct Packet {
    line: String,
    _credit: Option<crate::byte_credit::Credit>,
    used: Option<Arc<std::sync::atomic::AtomicUsize>>,
    failed: Option<Failure>,
}

impl Packet {
    fn control(line: String) -> Self {
        Self { line, used: None, failed: None, _credit: None }
    }

    fn response(response: Response, bytes: &Bytes) -> Result<Self, String> {
        let line = encode_response(&response);
        let credit = crate::byte_credit::Credit::reserve(bytes, line.capacity(), PIPE_BUDGET).ok_or("Extension response queue is full")?;
        Ok(Self { line, used: None, failed: None, _credit: Some(credit) })
    }

    fn write(mut self, stdin: &mut impl Write) -> std::io::Result<()> {
        stdin.write_all(self.line.as_bytes())?;
        self.failed = None;
        Ok(())
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        if let Some(used) = &self.used { used.fetch_sub(1, std::sync::atomic::Ordering::Relaxed); }
        if let Some(failed) = self.failed.take() { failed(); }
    }
}

struct Inbox {
    messages: Receiver<Packet>,
    actions: crate::extension_actions::Source,
}

pub struct Process {
    actions: crate::extension_actions::Source,
    input: Option<Sender<Packet>>,
    used: Arc<std::sync::atomic::AtomicUsize>,
    pub thread: JoinHandle<()>,
}

impl Process {
    pub fn start<P: Platform>(entry: &Installed, generation: u64, language: String, events: Sender<(String, u64, Update)>) -> std::io::Result<Self> {
        let (input, messages) = bounded(CAPACITY);
        let actions = crate::extension_actions::Source::default();
        let queue = Inbox { messages, actions: actions.clone() };
        let active = actions.clone();
        let entry = entry.clone();
        let id = entry.manifest.id.clone();
        let thread = thread::Builder::new().name(format!("aster-ext-{id}")).spawn(move || {
            let post = |update| { let _ = events.send((id.clone(), generation, update)); };
            let result = run::<P>(&entry, &language, queue, &post);
            active.revoke();
            if let Err(error) = result {
                post(Update::Failed(error));
            }
        })?;
        Ok(Self { input: Some(input), used: Default::default(), thread, actions })
    }

    fn enqueue(&self, line: String, failed: Option<Failure>) -> Result<(), CommandError> {
        use crossbeam_channel::TrySendError;
        use std::sync::atomic::Ordering::Relaxed;
        let input = self.input.as_ref().ok_or(CommandError::Stopped)?;
        let limit = if failed.is_some() { CAPACITY } else { CAPACITY - COMMAND_RESERVE };
        if self.used.fetch_add(1, Relaxed) >= limit {
            self.used.fetch_sub(1, Relaxed);
            return Err(CommandError::Busy);
        }
        let packet = Packet { line, used: Some(self.used.clone()), failed, _credit: None };
        input.try_send(packet).map_err(|error| {
            let code = if matches!(error, TrySendError::Full(_)) { CommandError::Busy } else { CommandError::Stopped };
            error.into_inner().failed = None;
            code
        })
    }

    pub fn send(&self, command: &str, title: &str, cwd: Option<&str>, failed: impl FnOnce() + Send + 'static) -> Result<(), CommandError> {
        let line = notification("command/run", Some(json!({"id": command, "pane": {"title": title, "cwd": cwd}})));
        self.enqueue(line, Some(Box::new(failed)))
    }

    pub fn output(&self, pane: u64, text: &str, dropped: u64) -> bool {
        self.used.load(std::sync::atomic::Ordering::Relaxed) < CAPACITY - COMMAND_RESERVE
            && output_line(pane, text, dropped).is_some_and(|line| self.enqueue(line, None).is_ok())
    }

    pub fn stop(&mut self) {
        self.actions.revoke();
        self.input.take();
    }
}

fn output_line(pane: u64, text: &str, dropped: u64) -> Option<String> {
    #[derive(serde::Serialize)]
    struct Params<'a> {
        dropped: u64,
        pane: u64,
        text: &'a str,
    }

    #[derive(serde::Serialize)]
    struct Output<'a> {
        jsonrpc: &'static str,
        method: &'static str,
        params: Params<'a>,
    }

    let message = Output { jsonrpc: "2.0", method: "pane/output", params: Params { dropped, pane, text } };
    let mut line = Vec::with_capacity(text.len() + 128);
    serde_json::to_writer(&mut line, &message).ok()?;
    line.push(b'\n');
    String::from_utf8(line).ok()
}

fn notification(method: &str, params: Option<Value>) -> String {
    encode_notification(&Notification { method: method.into(), params })
}

fn request(id: u64, method: &str, params: Option<Value>) -> String {
    encode_request(&Request { id: json!(id), method: method.into(), params })
}

fn run<P: Platform>(entry: &Installed, language: &str, input: Inbox, post: &impl Fn(Update)) -> Result<(), String> {
    let file = super::extensions::entry_path(&entry.directory, entry.manifest.command.as_deref().unwrap_or_default()).map_err(|e| e.message())?;
    let mut command = Command::new(file);
    let (stdout, out) = std::io::pipe().map_err(io_message)?;
    let (stderr, err) = std::io::pipe().map_err(io_message)?;
    let (read, stdin) = std::io::pipe().map_err(io_message)?;
    let pipes = (P::child_pipe(stdout).map_err(io_message)?, P::child_pipe(stderr).map_err(io_message)?, P::child_input(stdin).map_err(io_message)?);
    command.args(&entry.manifest.args).current_dir(&entry.directory).stdin(read).stdout(out).stderr(err);
    let mut child = P::spawn_extension(&mut command).map_err(io_message)?;
    drop(command);
    let last_stderr = Arc::new(Mutex::new(String::new()));
    let outcome = communicate(&mut child, &entry.manifest, language, input, post, &last_stderr, pipes);
    if let Err(error) = outcome {
        let error = aster_core::i18n::app_error(&error);
        let _ = child.kill();
        let _ = child.wait();
        let stderr = last_stderr.lock().unwrap_or_else(|e| e.into_inner());
        return Err(if stderr.is_empty() { error } else { format!("{error}: {stderr}") });
    }
    Ok(())
}

fn start_writer(stdin: Sink, outgoing: Receiver<Packet>) -> std::io::Result<Worker> {
    stdin.spawn(move |mut stream| {
        for line in outgoing {
            if line.write(&mut stream).is_err() { break; }
        }
    })
}

fn communicate(child: &mut Child, manifest: &aster_ext::Manifest, language: &str, input: Inbox, post: &impl Fn(Update), stderr: &Arc<Mutex<String>>, pipes: (Pipe, Pipe, Sink)) -> Result<(), String> {
    let (stdout, diagnostics, stdin) = pipes;
    let (incoming, messages) = bounded(64);
    let (out, outgoing) = bounded::<Packet>(2 * CAPACITY);
    let last = stderr.clone();
    let _diagnostics = diagnostics.spawn(move |stream| {
        let mut reader = BufReader::new(stream);
        while let Ok(Some(line)) = read_line(&mut reader) {
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end();
            if !line.is_empty() {
                *last.lock().unwrap_or_else(|e| e.into_inner()) = line.to_owned();
            }
        }
    }).map_err(io_message)?;
    let _writer = start_writer(stdin, outgoing).map_err(io_message)?;

    let reader = stdout.spawn(move |stream| {
        let bytes = Bytes::default();
        let mut reader = BufReader::new(stream);
        while let Ok(Some(line)) = read_line(&mut reader) {
            let Ok(line) = String::from_utf8(line) else { break };
            let line = Incoming::new(line, &bytes);
            let stop = line.is_err();
            if incoming.send(line).is_err() || stop { break; }
        }
    });
    let _reader = match reader {
        Ok(reader) => reader,
        Err(error) => {
            drop(out);
            return Err(io_message(error));
        }
    };
    protocol(child, manifest, language, input, messages, out, post)
}

fn protocol_wait(deadline: Option<Instant>, now: Instant) -> Duration {
    let fallback = Duration::from_secs(1);
    deadline.map_or(fallback, |at| at.saturating_duration_since(now).min(fallback))
}

fn protocol(child: &mut Child, manifest: &aster_ext::Manifest, language: &str, input: Inbox, messages: Receiver<Result<Incoming, String>>, out: Sender<Packet>, post: &impl Fn(Update)) -> Result<(), String> {
    let permissions = manifest.requested();
    let response_bytes = Bytes::default();
    let mut awaiting = Some(1);
    let mut deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut initialized = false;
    let Inbox { messages: input, actions } = input;
    let enqueue = |action, notification| actions.push(action, notification, |source| post(Update::Actions(source)));
    out.try_send(Packet::control(request(1, "initialize", Some(json!({"version": env!("CARGO_PKG_VERSION"), "language": language}))))).map_err(error_text)?;
    loop {
        if let Some(status) = child.try_wait().map_err(io_message)? {
            return Err(format!("Extension exited ({status})"));
        }
        if awaiting.is_some() && Instant::now() >= deadline {
            return Err("Extension request timed out".into());
        }
        select! {
            recv(input) -> message => match message {
                Ok(line) => out.try_send(line).map_err(error_text)?,
                Err(_) => {
                    let _ = out.try_send(Packet::control(notification("shutdown", None)));
                    drop(out);
                    return finish(child);
                }
            },
            recv(messages) -> line => {
                let incoming = line.map_err(|_| "Extension closed stdout")??;
                match decode_message(&incoming.line)? {
                    Message::Response(response) if response.id.as_u64().is_some() && response.id.as_u64() == awaiting => {
                        let result = response.result.map_err(|error| error.message)?;
                        if awaiting == Some(1) {
                            if !result.as_object().is_some_and(|result| result.is_empty()) {
                                return Err("Invalid initialize result".into());
                            }
                            initialized = true;
                            if manifest.profiles.provider && permissions.contains(&aster_ext::Permission::ProfilesList) {
                                out.try_send(Packet::control(request(2, "profiles/list", None))).map_err(error_text)?;
                                awaiting = Some(2);
                                deadline = Instant::now() + REQUEST_TIMEOUT;
                            } else {
                                awaiting = None;
                                post(Update::Ready(Vec::new()));
                            }
                        } else {
                            awaiting = None;
                            let profiles = serde_json::from_value(result).map_err(error_text)?;
                            post(Update::Ready(profiles));
                        }
                    }
                    Message::Notification(note) if initialized => {
                        if let Ok(action) = action(&permissions, &note.method, note.params) {
                            let _ = enqueue(action, true);
                        }
                    }
                    Message::Request(call) => {
                        let result = if initialized {
                            action(&permissions, &call.method, call.params).and_then(|action| enqueue(action, false))
                        } else {
                            Err(RpcError { code: -32000, message: "Extension is not initialized".into(), data: None })
                        };
                        if out.len() >= CAPACITY { return Err("Extension response queue is full".into()); }
                        let response = Response { id: call.id, result: result.map(|()| json!({})) };
                        out.try_send(Packet::response(response, &response_bytes)?).map_err(error_text)?;
                    }
                    _ => {}
                }
            },
            default(protocol_wait(awaiting.map(|_| deadline), Instant::now())) => {}
        }
    }
}

fn finish(child: &mut Child) -> Result<(), String> {
    let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
    while Instant::now() < deadline {
        if child.try_wait().map_err(io_message)?.is_some() {
            return Ok(());
        }
        thread::sleep(POLL);
    }
    if child.try_wait().map_err(io_message)?.is_none() {
        let _ = child.kill();
        child.wait().map_err(io_message)?;
    }
    Ok(())
}

fn read_line(reader: &mut impl BufRead) -> std::io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    reader.take(MAX_LINE + 1).read_until(b'\n', &mut bytes)?;
    if bytes.len() as u64 > MAX_LINE {
        return Err(std::io::Error::other("Extension message is too large"));
    }
    if bytes.is_empty() {
        return Ok(None);
    }
    Ok(Some(bytes))
}

fn action(permissions: &aster_ext::Permissions, method: &str, params: Option<Value>) -> Result<Action, RpcError> {
    use aster_ext::Permission;
    let required = match method { "pane/write" => Some(Permission::PaneWrite), "clipboard/set" => Some(Permission::ClipboardSet), _ => None };
    if required.is_some_and(|p| !permissions.contains(&p)) {
        return Err(RpcError { code: -32003, message: "Permission denied".into(), data: None });
    }
    let make = match method {
        "pane/write" => Action::Write,
        "notify" => Action::Notify,
        "clipboard/set" => Action::Clipboard,
        _ => return Err(RpcError { code: -32601, message: "Method not found".into(), data: None }),
    };
    match params.and_then(|mut params| params.as_object_mut()?.remove("text")) {
        Some(Value::String(text)) => Ok(make(text)),
        _ => Err(RpcError { code: -32602, message: "Expected text".into(), data: None }),
    }
}

fn io_message(error: std::io::Error) -> String {
    aster_core::extension_error::ExtensionError::Io(error).message()
}

fn error_text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[cfg(test)]
#[path = "../test/extension_process.rs"]
mod tests;
