use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use windows::core::{HSTRING, Owned};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{RegCreateKeyExW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ};

#[derive(Debug, PartialEq, Eq)]
pub enum Value {
    Text(OsString),
    Dword(u32),
}

impl Value {
    pub fn text(value: impl Into<OsString>) -> Self { Self::Text(value.into()) }

    fn encode(&self) -> io::Result<(windows::Win32::System::Registry::REG_VALUE_TYPE, Vec<u8>)> {
        let (kind, bytes) = match self {
            Self::Text(value) => {
                if value.as_encoded_bytes().contains(&0) { return Err(io::ErrorKind::InvalidInput.into()); }
                (REG_SZ, reg_sz(value))
            }
            Self::Dword(value) => (REG_DWORD, value.to_le_bytes().to_vec()),
        };
        u32::try_from(bytes.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        Ok((kind, bytes))
    }
}

pub(super) fn reg_sz(value: &OsStr) -> Vec<u8> {
    value.encode_wide().chain([0]).flat_map(u16::to_le_bytes).collect()
}

pub(super) fn quoted(exe: &Path, suffix: &str) -> OsString {
    let mut value = OsString::from("\"");
    value.push(exe);
    value.push("\"");
    value.push(suffix);
    value
}

pub(super) fn status(error: WIN32_ERROR) -> io::Result<()> {
    error.ok().map_err(|_| io::Error::from_raw_os_error(error.0 as i32))
}

pub fn read_text(path: &str, name: &str) -> io::Result<Option<OsString>> {
    read_from(HKEY_CURRENT_USER, path, name)
}

pub(super) fn read_from(root: HKEY, path: &str, name: &str) -> io::Result<Option<OsString>> {
    let (path, name) = (HSTRING::from(path), HSTRING::from(name));
    query_text(|buffer, len| unsafe {
        let data = buffer.map(|units| units.as_mut_ptr().cast());
        RegGetValueW(root, &path, &name, RRF_RT_REG_SZ, None, data, Some(len))
    })
}

fn query_text(mut query: impl FnMut(Option<&mut [u16]>, &mut u32) -> WIN32_ERROR) -> io::Result<Option<OsString>> {
    let mut len = 0;
    let result = query(None, &mut len);
    if matches!(result, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) { return Ok(None); }
    status(result)?;
    loop {
        let capacity = len;
        let mut text = vec![0u16; (capacity as usize).div_ceil(2)];
        let result = query(Some(&mut text), &mut len);
        if result == ERROR_MORE_DATA && len > capacity { continue; }
        if matches!(result, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) { return Ok(None); }
        status(result)?;
        if len > capacity || !len.is_multiple_of(2) { return Err(io::ErrorKind::InvalidData.into()); }
        let text = &text[..len as usize / 2];
        let end = text.iter().position(|&unit| unit == 0).unwrap_or(text.len());
        return Ok(Some(OsString::from_wide(&text[..end])));
    }
}

pub fn write(path: &str, values: &[(&str, Value)]) -> io::Result<()> {
    let path = HSTRING::from(path);
    for (name, value) in values {
        let name = HSTRING::from(*name);
        let (kind, bytes) = value.encode()?;
        status(unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &path, &name, kind.0, Some(bytes.as_ptr().cast()), bytes.len() as u32) })?;
    }
    Ok(())
}

pub fn set(path: &str, values: &[(&str, Value)]) -> io::Result<()> {
    let mut key = HKEY::default();
    status(unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, &HSTRING::from(path), None, None, REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None) })?;
    let key = unsafe { Owned::new(key) };
    for (name, value) in values {
        let (kind, bytes) = value.encode()?;
        status(unsafe { RegSetValueExW(*key, &HSTRING::from(*name), None, kind, Some(&bytes)) })?;
    }
    Ok(())
}

pub fn remove(path: &str) -> bool {
    delete(path).is_ok()
}

pub fn delete(path: &str) -> io::Result<()> {
    match unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(path)) } {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
        error => status(error),
    }
}

#[cfg(test)]
#[path = "../test/shell_registry.rs"]
mod tests;
