use std::io;
use crate::shell_registry::{self, status, Value};
use std::path::Path;
use windows::core::HSTRING;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyValueW};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const ASTER: &str = "Aster";

fn run_value(executable: &Path, args: &[&str]) -> std::ffi::OsString {
    let mut value = shell_registry::quoted(executable, "");
    for arg in args {
        value.push(" ");
        value.push(super::conpty::quote_arg(arg));
    }
    value
}

pub fn set(enabled: bool, args: &[&str]) -> io::Result<()> {
    if !enabled {
        let result = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN), &HSTRING::from(ASTER)) };
        return match result {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
            _ => status(result),
        };
    }
    let value = run_value(&std::env::current_exe()?, args);
    shell_registry::write(RUN, &[(ASTER, Value::Text(value))])
}

#[cfg(test)]
#[path = "../test/autostart.rs"]
mod tests;
