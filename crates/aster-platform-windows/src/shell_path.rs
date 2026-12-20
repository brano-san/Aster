use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use windows::core::{GUID, HSTRING, PWSTR, Result};
use windows::Win32::Foundation::E_POINTER;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{GetCurrentProcessExplicitAppUserModelID, IShellItem, KF_FLAG_DEFAULT, SHGetKnownFolderPath, SIGDN_FILESYSPATH};

struct TaskString(PWSTR);

impl TaskString {
    unsafe fn take(value: PWSTR) -> Result<Self> {
        if value.is_null() { return Err(E_POINTER.into()); }
        Ok(Self(value))
    }

    fn wide(&self) -> &[u16] { unsafe { self.0.as_wide() } }

    fn path(&self) -> PathBuf { OsString::from_wide(self.wide()).into() }
}

impl Drop for TaskString {
    fn drop(&mut self) { unsafe { CoTaskMemFree(Some(self.0.0.cast())) }; }
}

pub(super) fn known_folder(id: &GUID) -> Result<PathBuf> {
    Ok(unsafe { TaskString::take(SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?)? }.path())
}

pub(super) fn folder_path(item: &IShellItem) -> Result<PathBuf> {
    Ok(unsafe { TaskString::take(item.GetDisplayName(SIGDN_FILESYSPATH)?)? }.path())
}

pub(super) fn app_id() -> Result<Option<HSTRING>> {
    let Ok(value) = (unsafe { GetCurrentProcessExplicitAppUserModelID() }) else { return Ok(None) };
    let value = unsafe { TaskString::take(value)? };
    Ok((!value.wide().is_empty()).then(|| HSTRING::from_wide(value.wide())))
}

#[cfg(test)]
#[path = "../test/shell_path.rs"]
mod tests;
