use aster_platform::graphics_file::{invalid, read, temporary};
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use windows::Win32::Foundation::{GENERIC_READ, HANDLE};
use windows::Win32::Storage::FileSystem::{FileDispositionInfo, GetFileType, GetFinalPathNameByHandleW, SetFileInformationByHandle, DELETE, FILE_DISPOSITION_INFO, FILE_NAME_NORMALIZED, FILE_TYPE_DISK};

fn drive_path(path: &Path) -> bool {
    path.is_absolute() && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && path.components().skip(1).all(|c| match c {
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                let base = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
                let port = base.strip_prefix("COM").or_else(|| base.strip_prefix("LPT"));
                !name.contains(':') && !matches!(base.as_str(), "NUL" | "CON" | "AUX" | "PRN" | "CONIN$" | "CONOUT$")
                    && !port.is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
            }
            Component::RootDir => true,
            _ => false,
        })
}

pub fn load(path: &Path, remove: bool, limit: usize) -> io::Result<Vec<u8>> {
    if !drive_path(path) { return Err(invalid()); }
    let path = path.canonicalize()?;
    if !drive_path(&path) || !path.is_file() { return Err(invalid()); }
    let root = remove.then(|| std::env::temp_dir().canonicalize()).transpose()?;
    if root.as_ref().is_some_and(|root| !temporary(&path, root)) { return Err(invalid()); }
    let access = GENERIC_READ.0 | if remove { DELETE.0 } else { 0 };
    let file = OpenOptions::new().access_mode(access).open(&path)?;
    let handle = HANDLE(file.as_raw_handle());
    unsafe {
        if GetFileType(handle) != FILE_TYPE_DISK { return Err(invalid()); }
        let mut wide = vec![0; 32768];
        let len = GetFinalPathNameByHandleW(handle, &mut wide, FILE_NAME_NORMALIZED) as usize;
        if len == 0 || len >= wide.len() { return Err(invalid()); }
        let actual = PathBuf::from(OsString::from_wide(&wide[..len]));
        if actual != path { return Err(invalid()); }
        let bytes = read(&file, limit)?;
        if remove {
            let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
            SetFileInformationByHandle(handle, FileDispositionInfo, (&disposition as *const FILE_DISPOSITION_INFO).cast(), std::mem::size_of_val(&disposition) as u32)?;
        }
        Ok(bytes)
    }
}

#[cfg(test)]
#[path = "../test/graphics_file.rs"]
mod tests;
