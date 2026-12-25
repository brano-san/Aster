use crate::pty_host::{integrity, pipe_client, sid, PipeIo, Security};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use aster_platform::instance::{self as wire, QuerySink};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::{ERROR_PIPE_BUSY, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION};
use windows::Win32::System::Pipes::{CreateNamedPipeW, GetNamedPipeClientSessionId, GetNamedPipeServerProcessId, GetNamedPipeServerSessionId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject};



fn name() -> String {
    if let Some(own) = std::env::var_os("ASTER_INSTANCE") {
        return format!(r"\\.\pipe\{}", own.to_string_lossy());
    }
    let user: String = std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let session = std::env::var("SESSIONNAME").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>();
    format!(r"\\.\pipe\aster-instance-{user}-{session}")
}

#[derive(Clone)]
struct InstanceOwner {
    user: String,
    integrity: String,
    session: u32,
}

impl InstanceOwner {
    fn current() -> io::Result<Self> {
        windows::core::link!("kernel32.dll" "system" fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> windows::core::BOOL);
        let mut session = 0;
        unsafe { ProcessIdToSessionId(std::process::id(), &mut session).ok() }.map_err(io::Error::other)?;
        let user = sid(unsafe { GetCurrentProcess() })?;
        Ok(Self { user, session, integrity: integrity(unsafe { GetCurrentProcess() })? })
    }

    fn matches(&self, pipe: &File, process: HANDLE) -> io::Result<bool> {
        let mut session = 0;
        unsafe { GetNamedPipeServerSessionId(HANDLE(pipe.as_raw_handle()), &mut session) }.map_err(io::Error::other)?;
        self.verify(session, process)
    }

    fn verify(&self, session: u32, process: HANDLE) -> io::Result<bool> {
        Ok(session == self.session && sid(process)? == self.user && integrity(process)? == self.integrity)
    }

    fn accepts(&self, pipe: HANDLE) -> io::Result<bool> {
        let mut session = 0;
        unsafe { GetNamedPipeClientSessionId(pipe, &mut session) }.map_err(io::Error::other)?;
        let process = pipe_client(pipe)?;
        self.verify(session, HANDLE(process.as_raw_handle()))
    }
}

#[derive(Clone)]
struct DelegatedScope {
    image: PathBuf,
    owner: InstanceOwner,
}

impl DelegatedScope {
    fn current() -> Option<Self> {
        let image = std::env::current_exe().and_then(std::fs::canonicalize).ok()?;
        Some(Self { image, owner: InstanceOwner::current().ok()? })
    }

    fn name(&self) -> String {
        let hash = self.image.as_os_str().encode_wide().flat_map(u16::to_le_bytes)
            .fold(0xcbf29ce484222325u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3));
        format!(r"\\.\pipe\aster-defterm-instance-v1-{}-{}-{hash:016x}", self.owner.session, self.owner.user)
    }

    fn matches(&self, pipe: &File, process: HANDLE) -> io::Result<bool> {
        if !self.owner.matches(pipe, process)? { return Ok(false); }
        let image = process_path(process).map_err(io::Error::other)?;
        Ok(crate::shortcut::same_path(&self.image, &image))
    }

    fn allows(&self, pipe: &File) -> bool {
        let Ok(Some(process)) = pipe_process(pipe, PROCESS_QUERY_LIMITED_INFORMATION, false) else { return false };
        self.matches(pipe, HANDLE(process.as_raw_handle())).unwrap_or(false)
    }
}

fn create(name: &str, first: bool) -> io::Result<File> {
    let access = FILE_FLAG_OVERLAPPED | PIPE_ACCESS_DUPLEX;
    let flags = if first { access | FILE_FLAG_FIRST_PIPE_INSTANCE } else { access };
    let security = Security::current_user()?;
    let handle = unsafe { CreateNamedPipeW(&HSTRING::from(name), flags, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, 0, 64 * 1024, 0, Some(&security.attributes())) };
    if handle == INVALID_HANDLE_VALUE || handle.is_invalid() { return Err(io::Error::last_os_error()); }
    Ok(unsafe { File::from_raw_handle(handle.0) })
}

#[cfg(test)]
fn listen(wake: Arc<dyn Fn() + Send + Sync>) -> Option<Receiver<String>> {
    listen_at(name(), false, wake)
}

pub fn delegated_listen(wake: Arc<dyn Fn() + Send + Sync>) -> Option<wire::LaunchInbox> {
    listen_inner(DelegatedScope::current()?.name(), true, wake, None)
}

#[cfg(test)]
fn listen_at(name: String, private: bool, wake: Arc<dyn Fn() + Send + Sync>) -> Option<Receiver<String>> {
    listen_inner(name, private, wake, None).map(|inbox| inbox.messages)
}

pub fn listen_queries(wake: Arc<dyn Fn() + Send + Sync>, queries: QuerySink) -> Option<wire::LaunchInbox> {
    listen_inner(name(), false, wake, Some(queries))
}

fn reopen<T>(mut open: impl FnMut() -> io::Result<T>, pause: impl Fn(Duration)) -> io::Result<T> {
    let mut retry = aster_platform::accept::AcceptRetry::default();
    loop {
        let opened = retry.poll(|| open().map(Some), &pause, |kind| tracing::warn!("instance listener deferred: {kind}"))?;
        if let Some(pipe) = opened { return Ok(pipe); }
    }
}

fn listen_inner(name: String, private: bool, wake: Arc<dyn Fn() + Send + Sync>, queries: Option<QuerySink>) -> Option<wire::LaunchInbox> {
    let owner = InstanceOwner::current().ok()?;
    let mut file = PipeIo::timed(create(&name, true).ok()?, 30_000).ok()?;
    let server = wire::Server::default();
    let (tx, rx) = wire::launch_channel();
    let thread = if private { "aster-defterm-instance" } else { "aster-instance" };
    let spawned = std::thread::Builder::new().name(thread.into()).spawn(move || loop {
        let connected = file.accept().is_ok();
        let Ok(next) = reopen(|| create(&name, false).and_then(|file| PipeIo::timed(file, 30_000)), std::thread::sleep)
            .inspect_err(|error| tracing::error!("instance listener stopped: {error}")) else { return };
        let client = std::mem::replace(&mut file, next);
        if !connected || !owner.accepts(client.handle()).unwrap_or(false) { continue; }
        server.serve(client, tx.clone(), queries.clone(), wake.clone(), |pipe, timeout| { pipe.set_timeout(timeout); Ok(()) });
    });
    spawned.ok().map(|_| rx)
}

pub fn query(message: &str) -> io::Result<String> { query_at(&name(), message) }

fn query_at(endpoint: &str, message: &str) -> io::Result<String> {
    let owner = InstanceOwner::current()?;
    let until = Instant::now() + Duration::from_secs(5);
    let pipe = loop {
        match OpenOptions::new().read(true).write(true).custom_flags(FILE_FLAG_OVERLAPPED.0).security_qos_flags(SECURITY_IDENTIFICATION.0).open(endpoint) {
            Ok(pipe) => break pipe,
            Err(e) if e.raw_os_error() == Some(231) && Instant::now() < until => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => return Err(e),
        }
    };
    let process = pipe_process(&pipe, PROCESS_QUERY_LIMITED_INFORMATION, false)?.ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?;
    if !owner.matches(&pipe, HANDLE(process.as_raw_handle()))? { return Err(io::Error::from(io::ErrorKind::PermissionDenied)); }
    allow_foreground(&pipe);
    let mut pipe = PipeIo::timed(pipe, 30_000)?;
    wire::write_request(&mut pipe, message)?;
    wire::read_reply_timed(pipe, |pipe, left| { pipe.set_timeout(left); Ok(()) })
}

pub fn delegated_send(message: &str) -> bool {
    DelegatedScope::current().is_some_and(|scope| send_at(&scope.name(), message, &scope))
}

fn send_at(name: &str, message: &str, expected: &DelegatedScope) -> bool {
    let mut options = OpenOptions::new();
    options.read(true).write(true).custom_flags(FILE_FLAG_OVERLAPPED.0).security_qos_flags(SECURITY_IDENTIFICATION.0);
    for _ in 0..40 {
        match options.open(name) {
            Ok(pipe) => {
                if !expected.allows(&pipe) { return false; }
                allow_foreground(&pipe);
                let Ok(mut pipe) = PipeIo::timed(pipe, 2_000) else { return false };
                return wire::forward(&mut pipe, message).is_ok();
            }
            Err(e) if e.raw_os_error() == Some(231) => std::thread::sleep(std::time::Duration::from_millis(25)),
            Err(_) => return false,
        }
    }
    false
}

fn allow_foreground(pipe: &File) {
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut pid) }.is_ok() {
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid) };
    }
}

pub(super) fn process_path(process: HANDLE) -> windows::core::Result<PathBuf> {
    let mut name = vec![0u16; 32768];
    let mut len = name.len() as u32;
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(name.as_mut_ptr()), &mut len)? };
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&name[..len as usize])))
}

pub fn stop_for_installation(installed: &Path, source: Option<&Path>) -> io::Result<()> {
    stop_for_installation_at(&name(), installed, source)
}

fn stop_for_installation_at(legacy: &str, installed: &Path, source: Option<&Path>) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let owner = InstanceOwner::current()?;
    let source = source.filter(|path| !crate::shortcut::same_path(installed, path));
    for candidate in std::iter::once(installed).chain(source) {
        let image = match std::fs::canonicalize(candidate) {
            Ok(image) => image,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let scope = DelegatedScope { image, owner: owner.clone() };
        stop_at(&scope.name(), deadline, |pipe, process| scope.matches(pipe, process))?;
    }
    stop_at(legacy, deadline, |pipe, process| {
        if !owner.matches(pipe, process)? { return Ok(false); }
        let image = process_path(process).map_err(io::Error::other)?;
        Ok(crate::shortcut::same_path(&image, installed) || source.is_some_and(|path| crate::shortcut::same_path(&image, path)))
    })
}

fn pipe_process(pipe: &File, access: PROCESS_ACCESS_RIGHTS, ignore_self: bool) -> io::Result<Option<OwnedHandle>> {
    let mut pid = 0;
    unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut pid) }.map_err(io::Error::other)?;
    if ignore_self && pid == std::process::id() { return Ok(None); }
    let process = unsafe { OpenProcess(access, false, pid) }.map_err(io::Error::other)?;
    Ok(Some(unsafe { OwnedHandle::from_raw_handle(process.0) }))
}

fn quit_timeout() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, aster_core::installation::quit_timeout())
}

fn stop_at(name: &str, deadline: Instant, eligible: impl FnOnce(&File, HANDLE) -> io::Result<bool>) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).custom_flags(FILE_FLAG_OVERLAPPED.0).security_qos_flags(SECURITY_IDENTIFICATION.0);
    let pipe = loop {
        match options.open(name) {
            Ok(pipe) => break pipe,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() { return Err(quit_timeout()); }
                std::thread::sleep(remaining.min(Duration::from_millis(25)));
            }
            Err(error) => return Err(error),
        }
    };
    let Some(process) = pipe_process(&pipe, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, true)? else { return Ok(()) };
    let handle = HANDLE(process.as_raw_handle());
    if !eligible(&pipe, handle)? { return Ok(()); }
    if Instant::now() >= deadline { return Err(quit_timeout()); }
    let mut pipe = PipeIo::timed(pipe, deadline.saturating_duration_since(Instant::now()).as_millis() as u32)?;
    pipe.write_all(aster_platform::INSTALLATION_QUIT.as_bytes())?;
    drop(pipe);
    let remaining = deadline.saturating_duration_since(Instant::now());
    match unsafe { WaitForSingleObject(handle, remaining.as_millis() as u32) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err(quit_timeout()),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(test)]
#[path = "../test/instance.rs"]
mod tests;
