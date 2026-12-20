use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_IO_PENDING, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::ConnectNamedPipe;
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject, INFINITE};

fn raw(handle: &OwnedHandle) -> HANDLE { HANDLE(handle.as_raw_handle()) }

pub(super) fn event() -> io::Result<OwnedHandle> {
    let handle = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?;
    Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

pub(super) fn wait_event(event: &OwnedHandle, ms: u32) -> io::Result<bool> {
    match unsafe { WaitForSingleObject(raw(event), ms) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(io::Error::last_os_error()),
    }
}

pub(super) unsafe fn cancel(handle: HANDLE, io: &OVERLAPPED) {
    unsafe {
        let _ = CancelIoEx(handle, Some(io));
        let _ = GetOverlappedResult(handle, io, &mut 0, true);
    }
}

pub(super) enum Operation<'a> {
    Connect,
    Read(&'a mut [u8]),
    Write(&'a [u8]),
}

#[derive(Clone, Copy)]
pub(super) enum Limit {
    Millis(u32),
    Until(Instant),
}

pub(super) struct Direction(OwnedHandle);

impl Direction {
    pub(super) fn new() -> io::Result<Self> { event().map(Self) }

    pub(super) fn transfer(&mut self, pipe: &OwnedHandle, limit: Limit, operation: Operation<'_>) -> io::Result<usize> {
        if matches!(limit, Limit::Until(end) if Instant::now() >= end) { return Err(io::ErrorKind::TimedOut.into()); }
        let handle = raw(pipe);
        unsafe { ResetEvent(raw(&self.0)) }?;
        let mut state = OVERLAPPED { hEvent: raw(&self.0), ..Default::default() };
        let started = unsafe {
            match operation {
                Operation::Connect => ConnectNamedPipe(handle, Some(&mut state)),
                Operation::Read(bytes) => ReadFile(handle, Some(bytes), None, Some(&mut state)),
                Operation::Write(bytes) => WriteFile(handle, Some(bytes), None, Some(&mut state)),
            }
        };
        if let Err(error) = started {
            if error.code() != ERROR_IO_PENDING.to_hresult() { return Err(error.into()); }
            let ms = match limit {
                Limit::Millis(ms) => ms,
                Limit::Until(end) => end.saturating_duration_since(Instant::now()).as_millis().min(u128::from(INFINITE - 1)) as u32,
            };
            match wait_event(&self.0, ms) {
                Ok(true) => {}
                result => {
                    unsafe { cancel(handle, &state); }
                    return Err(result.err().unwrap_or_else(|| io::ErrorKind::TimedOut.into()));
                }
            }
        }
        let mut transferred = 0;
        unsafe { GetOverlappedResult(handle, &state, &mut transferred, true) }?;
        Ok(transferred as usize)
    }
}

#[cfg(test)]
#[path = "../test/pipe_io.rs"]
mod tests;
