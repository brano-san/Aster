use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{LockFileEx, LOCKFILE_EXCLUSIVE_LOCK};
use windows::Win32::System::IO::OVERLAPPED;

pub fn lock(path: &Path) -> io::Result<File> {
    acquire(path, false)
}

pub fn try_lock(path: &Path) -> io::Result<Option<File>> {
    match acquire(path, true) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
        Err(error) => Err(error),
    }
}

fn acquire(path: &Path, immediate: bool) -> io::Result<File> {
    let mut flags = LOCKFILE_EXCLUSIVE_LOCK;
    if immediate { flags |= windows::Win32::Storage::FileSystem::LOCKFILE_FAIL_IMMEDIATELY; }
    let file = OpenOptions::new().write(true).create(true).truncate(false).open(path)?;
    let mut offset = OVERLAPPED::default();
    unsafe { LockFileEx(HANDLE(file.as_raw_handle()), flags, None, 1, 0, &mut offset) }
        .map_err(|error| {
            if error.code() == windows::core::HRESULT::from_win32(windows::Win32::Foundation::ERROR_LOCK_VIOLATION.0) {
                io::Error::from(io::ErrorKind::WouldBlock)
            } else { io::Error::other(error) }
        })?;
    Ok(file)
}
