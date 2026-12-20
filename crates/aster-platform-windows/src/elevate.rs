use aster_platform::host::{self, Reader, Writer};
use aster_platform::{PlatformError, SpawnRequest, Spawned};
use crate::pty_host::{sid, PipeIo, Security};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION};
use windows::Win32::System::Pipes::{CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessId, OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

const CONNECT_MS: u32 = 120_000;
const CONNECT_SLICE_MS: u32 = 250;
const HANDSHAKE_MS: u32 = 30_000;

fn fail(error: impl std::fmt::Display) -> PlatformError { PlatformError::new(-1, error.to_string()) }

fn pipe_name(base: &str) -> String { format!(r"\\.\pipe\{base}") }

fn token() -> Result<String, PlatformError> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(fail)?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

fn hosted(req: &SpawnRequest, launch: impl FnOnce(&str, &str) -> Result<OwnedHandle, PlatformError>) -> Result<Spawned, PlatformError> {
    let base = format!("aster-host-{}-{}", std::process::id(), token()?);
    let secret = token()?;
    let security = Security::current_user().map_err(fail)?;
    let handle = unsafe {
        CreateNamedPipeW(&HSTRING::from(pipe_name(&base)), PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 64 * 1024, 64 * 1024, 0, Some(&security.attributes()))
    };
    if handle.is_invalid() { return Err(fail(io::Error::last_os_error())); }
    let mut pipe = PipeIo::timed(unsafe { File::from_raw_handle(handle.0) }, HANDSHAKE_MS).map_err(fail)?;
    let child = launch(&base, &secret)?;
    accept_while_running(&mut pipe, &child, CONNECT_MS).map_err(fail)?;
    let mut pid = 0;
    unsafe { GetNamedPipeClientProcessId(handle, &mut pid) }.map_err(fail)?;
    if pid == 0 || pid != unsafe { GetProcessId(HANDLE(child.as_raw_handle())) } {
        return Err(fail("unexpected terminal host process"));
    }
    let (reader, writer, streaming) = pipe.split().map_err(fail)?;
    host::client_with_ready(reader, Box::new(writer), &secret, req, || streaming.store(true, Ordering::Release))
}

fn accept_while_running(pipe: &mut PipeIo, child: &OwnedHandle, total_ms: u32) -> io::Result<()> {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(total_ms.into());
    loop {
        let left = end.saturating_duration_since(std::time::Instant::now()).as_millis().min(u128::from(CONNECT_SLICE_MS)) as u32;
        match pipe.accept_for(left) {
            Err(error) if error.kind() == io::ErrorKind::TimedOut && left > 0 => {}
            result => return result,
        }
        if unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), 0) } == WAIT_OBJECT_0 {
            return pipe.accept_for(0).map_err(|_| io::Error::other("the terminal host exited before connecting"));
        }
    }
}

struct Reply(PipeIo, Arc<AtomicBool>);

impl Write for Reply {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.1.store(true, Ordering::Release);
        self.0.write(data)
    }

    fn flush(&mut self) -> io::Result<()> { self.0.flush() }
}

pub fn connect(base: &str) -> Result<(Reader, Writer), PlatformError> {
    let (parent, nonce) = base.strip_prefix("aster-host-").and_then(|s| s.split_once('-')).ok_or_else(|| fail("invalid host endpoint"))?;
    let expected = parent.parse::<u32>().map_err(fail)?;
    if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(fail("invalid host nonce")); }
    let file = OpenOptions::new().read(true).write(true).custom_flags(FILE_FLAG_OVERLAPPED.0)
        .security_qos_flags(SECURITY_IDENTIFICATION.0).open(pipe_name(base)).map_err(fail)?;
    let mut pid = 0;
    unsafe { GetNamedPipeServerProcessId(HANDLE(file.as_raw_handle()), &mut pid) }.map_err(fail)?;
    if pid != expected { return Err(fail("unexpected terminal host parent")); }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.map_err(fail)?;
    let _parent = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    if sid(handle).map_err(fail)? != sid(unsafe { GetCurrentProcess() }).map_err(fail)?
        || !crate::shortcut::same_path(&crate::instance::process_path(handle).map_err(fail)?, &std::env::current_exe().map_err(fail)?) {
        return Err(fail("terminal host parent identity mismatch"));
    }
    let (reader, writer, streaming) = PipeIo::timed(file, HANDSHAKE_MS).and_then(PipeIo::split).map_err(fail)?;
    Ok((reader, Box::new(Reply(writer, streaming))))
}

fn run_as_administrator(base: &str, token: &str) -> Result<OwnedHandle, PlatformError> {
    let exe = std::env::current_exe().map_err(|e| PlatformError::new(-1, e.to_string()))?;
    let file = HSTRING::from(exe.as_os_str());
    let params = HSTRING::from(format!("--host {base} {token}"));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) if !info.hProcess.is_invalid() => Ok(unsafe { OwnedHandle::from_raw_handle(info.hProcess.0) }),
        Ok(()) => Err(fail("missing terminal host process")),
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Err(PlatformError::new(1223, "The administrator request was declined")),
        Err(e) => Err(PlatformError::new(-1, format!("cannot start the administrator host: {e}"))),
    }
}

pub fn spawn_elevated(req: &SpawnRequest) -> Result<Spawned, PlatformError> {
    hosted(req, run_as_administrator)
}

#[cfg(test)]
#[path = "../test/elevate.rs"]
mod tests;
