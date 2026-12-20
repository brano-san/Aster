use crate::pipe_io::{cancel, event, wait_event, Direction, Limit, Operation};
use aster_platform::host::persistent::{Connection, Listener};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc};
use std::time::Duration;
use windows::core::{HSTRING, Owned, PWSTR};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL, INVALID_HANDLE_VALUE};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, SID_AND_ATTRIBUTES, TOKEN_INFORMATION_CLASS, TokenUser, TokenIntegrityLevel};
use windows::Win32::Storage::FileSystem::{CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_MODE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION};

const IO_TIMEOUT_MS: u32 = 5000;

fn raw(handle: &OwnedHandle) -> HANDLE { HANDLE(handle.as_raw_handle()) }

pub(super) fn sid(process: HANDLE) -> io::Result<String> { token_sid(process, TokenUser) }

pub(super) fn integrity(process: HANDLE) -> io::Result<String> { token_sid(process, TokenIntegrityLevel) }

fn token_sid(process: HANDLE, class: TOKEN_INFORMATION_CLASS) -> io::Result<String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }?;
    let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    let mut len = 0;
    let _ = unsafe { GetTokenInformation(raw(&token), class, None, 0, &mut len) };
    if len < size_of::<SID_AND_ATTRIBUTES>() as u32 { return Err(io::Error::last_os_error()); }
    let mut data = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
    unsafe { GetTokenInformation(raw(&token), class, Some(data.as_mut_ptr().cast()), len, &mut len) }?;
    let user = unsafe { &*data.as_ptr().cast::<SID_AND_ATTRIBUTES>() };
    let mut text = PWSTR::null();
    unsafe { ConvertSidToStringSidW(user.Sid, &mut text) }?;
    let _memory = unsafe { Owned::new(HLOCAL(text.0.cast())) };
    unsafe { text.to_string() }.map_err(io::Error::other)
}

pub fn endpoint() -> io::Result<String> {
    let hash = sid(unsafe { GetCurrentProcess() })?.bytes().fold(0xcbf29ce484222325u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3));
    Ok(format!(r"\\.\pipe\aster-pty-{hash:016x}"))
}

pub(super) struct Security(Owned<HLOCAL>);

impl Security {
    pub(super) fn current_user() -> io::Result<Self> {
        Self::from_sddl(&format!("D:P(A;;GA;;;{})", sid(unsafe { GetCurrentProcess() })?))
    }

    pub(super) fn from_sddl(sddl: &str) -> io::Result<Self> {
        let sddl = HSTRING::from(sddl);
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&sddl, SDDL_REVISION_1, &mut descriptor, None) }?;
        Ok(Self(unsafe { Owned::new(HLOCAL(descriptor.0)) }))
    }

    pub(super) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: self.0.0, ..Default::default() }
    }
}

pub fn create_token(path: &Path) -> io::Result<File> {
    create_private(path, FILE_SHARE_MODE(0))
}

pub fn create_log(path: &Path) -> io::Result<File> {
    create_private(path, windows::Win32::Storage::FileSystem::FILE_SHARE_READ)
}

fn create_private(path: &Path, sharing: FILE_SHARE_MODE) -> io::Result<File> {
    let security = Security::current_user()?;
    let handle = unsafe { CreateFileW(&HSTRING::from(path.as_os_str()), GENERIC_WRITE.0, sharing, Some(&security.attributes()), CREATE_NEW, FILE_ATTRIBUTE_NORMAL, None) }?;
    Ok(unsafe { File::from_raw_handle(handle.0) })
}

fn disconnected(error: &io::Error) -> bool {
    matches!(error.raw_os_error().map(|code| code as u32), Some(code) if [ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED].iter().any(|e| e.0 == code))
}

pub(super) struct PipeIo {
    timeout_ms: u32,
    pipe: Arc<OwnedHandle>,
    direction: Direction,
}

impl PipeIo {
    pub(super) fn timed(file: File, timeout_ms: u32) -> io::Result<Self> {
        Ok(Self { pipe: Arc::new(file.into()), direction: Direction::new()?, timeout_ms })
    }

    pub(super) fn set_timeout(&mut self, timeout: std::time::Duration) { self.timeout_ms = timeout.as_millis().min(u128::from(u32::MAX)) as u32; }

    pub(super) fn handle(&self) -> HANDLE { raw(&self.pipe) }

    pub(super) fn accept(&mut self) -> io::Result<()> {
        self.accept_for(INFINITE)
    }

    pub(super) fn split(self) -> io::Result<(aster_platform::host::Reader, Self, Arc<AtomicBool>)> {
        let streaming = Arc::new(AtomicBool::new(false));
        let reader = PipeReader(Self { pipe: self.pipe.clone(), direction: Direction::new()?, timeout_ms: self.timeout_ms }, streaming.clone());
        Ok((Box::new(reader), self, streaming))
    }

    pub(super) fn accept_for(&mut self, ms: u32) -> io::Result<()> {
        match self.direction.transfer(&self.pipe, Limit::Millis(ms), Operation::Connect) {
            Err(e) if matches!(e.raw_os_error(), Some(code) if code == ERROR_PIPE_CONNECTED.0 as i32 || code == ERROR_NO_DATA.0 as i32) => Ok(()),
            result => result.map(|_| ()),
        }
    }

    fn read_timed(&mut self, ms: u32, bytes: &mut [u8]) -> io::Result<usize> {
        match self.direction.transfer(&self.pipe, Limit::Millis(ms), Operation::Read(bytes)) {
            Err(error) if disconnected(&error) => Ok(0),
            result => result,
        }
    }
}

struct PipeReader(PipeIo, Arc<AtomicBool>);

impl Read for PipeReader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let ms = if self.1.load(Ordering::Relaxed) {
            aster_platform::host::persistent::body_timeout(std::time::Instant::now())?
                .map_or(INFINITE, |left| left.as_millis().max(1) as u32)
        } else { self.0.timeout_ms };
        self.0.read_timed(ms, bytes)
    }
}

impl Read for PipeIo {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> { self.read_timed(self.timeout_ms, bytes) }
}

impl Write for PipeIo {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.direction.transfer(&self.pipe, Limit::Millis(self.timeout_ms), Operation::Write(bytes))
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

fn connection(pipe: OwnedHandle, server: bool) -> io::Result<Connection> {
    let pipe = Arc::new(pipe);
    let streaming = Arc::new(AtomicBool::new(false));
    let reader = PipeReader(PipeIo { pipe: pipe.clone(), direction: Direction::new()?, timeout_ms: IO_TIMEOUT_MS }, streaming.clone());
    let writer = PipeIo { pipe: pipe.clone(), direction: Direction::new()?, timeout_ms: IO_TIMEOUT_MS };
    Ok(Connection::new(Box::new(reader), Box::new(writer), move || {
        streaming.store(true, Ordering::Relaxed);
        Ok(())
    }).with_abort(move || unsafe {
        if server { let _ = DisconnectNamedPipe(raw(&pipe)); }
        else { let _ = CancelIoEx(raw(&pipe), None); }
    }))
}

struct Pending {
    pipe: Option<OwnedHandle>,
    event: OwnedHandle,
    overlapped: Box<OVERLAPPED>,
    waiting: bool,
}

impl Pending {
    fn new(name: &HSTRING, security: &Security, first: bool) -> io::Result<Self> {
        let event = event()?;
        let flags = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { FILE_FLAGS_AND_ATTRIBUTES(0) };
        let handle = unsafe { CreateNamedPipeW(name, flags, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, 64 * 1024, 64 * 1024, 0, Some(&security.attributes())) };
        if handle == INVALID_HANDLE_VALUE {
            let error = io::Error::last_os_error();
            return Err(if first && error.raw_os_error() == Some(ERROR_ACCESS_DENIED.0 as i32) { io::ErrorKind::AddrInUse.into() } else { error });
        }
        let pipe = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        let mut overlapped = Box::new(OVERLAPPED { hEvent: raw(&event), ..Default::default() });
        let waiting = loop {
            match unsafe { ConnectNamedPipe(handle, Some(&mut *overlapped)) } {
                Ok(()) => break false,
                Err(error) if error.code() == ERROR_PIPE_CONNECTED.to_hresult() => break false,
                Err(error) if error.code() == ERROR_IO_PENDING.to_hresult() => break true,
                Err(error) if error.code() == ERROR_NO_DATA.to_hresult() => unsafe { DisconnectNamedPipe(handle) }?,
                Err(error) => return Err(error.into()),
            }
        };
        Ok(Self { pipe: Some(pipe), event, overlapped, waiting })
    }

    fn ready(&mut self, timeout: Duration) -> io::Result<bool> {
        if !self.waiting { return Ok(true); }
        if !wait_event(&self.event, timeout.as_millis().min(u128::from(INFINITE - 1)) as u32)? { return Ok(false); }
        self.waiting = false;
        unsafe { GetOverlappedResult(raw(self.pipe.as_ref().unwrap()), &*self.overlapped, &mut 0, false) }?;
        Ok(true)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.waiting { unsafe { cancel(raw(self.pipe.as_ref().unwrap()), &self.overlapped); } }
    }
}

struct PipeListener {
    name: HSTRING,
    security: Security,
    pending: Pending,
    completion: aster_platform::accept::Completion,
}

pub(super) fn pipe_client(pipe: HANDLE) -> io::Result<OwnedHandle> {
    let mut pid = 0;
    unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) }?;
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }?;
    Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

fn same_owner(peer: HANDLE) -> io::Result<bool> {
    let current = unsafe { GetCurrentProcess() };
    Ok(sid(peer)? == sid(current)? && integrity(peer)? == integrity(current)?)
}

impl Listener for PipeListener {
    fn accept(&mut self, timeout: Duration) -> io::Result<Option<Connection>> {
        match self.completion.replace(&mut self.pending, |pending| pending.ready(timeout), || Pending::new(&self.name, &self.security, false)) {
            Ok(None) => Ok(None),
            Ok(Some(mut accepted)) => {
                let pipe = accepted.pipe.take().unwrap();
                if !pipe_client(raw(&pipe)).and_then(|client| same_owner(raw(&client))).unwrap_or(false) {
                    return Ok(None);
                }
                connection(pipe, true).map(Some)
            }
            Err(error) if disconnected(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

pub fn listen(name: &str) -> io::Result<Box<dyn Listener>> {
    if name != endpoint()? { return Err(io::ErrorKind::InvalidInput.into()); }
    let name = HSTRING::from(name);
    let security = Security::current_user()?;
    let pending = Pending::new(&name, &security, true)?;
    Ok(Box::new(PipeListener { name, security, pending, completion: Default::default() }))
}

pub fn connect(name: &str) -> io::Result<Connection> {
    let flags = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
    let handle = unsafe { CreateFileW(&HSTRING::from(name), GENERIC_READ.0 | GENERIC_WRITE.0, FILE_SHARE_MODE(0), None, OPEN_EXISTING, flags, None) }.map_err(io::Error::from)
        .map_err(|error| if error.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) { io::ErrorKind::WouldBlock.into() } else { error })?;
    let pipe = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    let mut pid = 0;
    unsafe { GetNamedPipeServerProcessId(handle, &mut pid) }?;
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }?;
    let process = unsafe { OwnedHandle::from_raw_handle(process.0) };
    if !same_owner(raw(&process))? {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "terminal host identity mismatch"));
    }
    connection(pipe, false)
}

pub fn start(endpoint: &str) -> io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command.args(["--pty-host", endpoint]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let flags = DETACHED_PROCESS.0 | CREATE_NEW_PROCESS_GROUP.0;
    match aster_platform::spawn_lock::spawn(command.creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB.0)) {
        Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED.0 as i32) => aster_platform::spawn_lock::spawn(command.creation_flags(flags)).map(|_| ()),
        result => result.map(|_| ()),
    }
}
