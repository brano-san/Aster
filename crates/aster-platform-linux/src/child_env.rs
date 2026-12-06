use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::process::Command;
use std::sync::OnceLock;

const DRIVER: &str = "LIBGL_ALWAYS_SOFTWARE";
const MARKER: &str = "ASTER_ORIGINAL_LIBGL_ALWAYS_SOFTWARE";
static ORIGINAL: OnceLock<Option<OsString>> = OnceLock::new();

fn original_driver(marker: Option<OsString>, inherited: Option<OsString>) -> Option<OsString> {
    match marker {
        Some(value) => value.as_bytes().strip_prefix(b"=").map(|bytes| OsStr::from_bytes(bytes).to_owned()),
        None => inherited,
    }
}

fn original() -> &'static Option<OsString> {
    ORIGINAL.get_or_init(|| original_driver(std::env::var_os(MARKER), std::env::var_os(DRIVER)))
}

pub fn prepare_graphics(software: bool) {
    let previous = original();
    std::env::remove_var(MARKER);
    if software {
        std::env::set_var(DRIVER, "1");
    } else {
        match previous {
            Some(value) => std::env::set_var(DRIVER, value),
            None => std::env::remove_var(DRIVER),
        }
    }
}

fn previous_marker(key: &OsStr) -> bool { key == MARKER || key.as_bytes().starts_with(b"ASTER_PREVIOUS_") }

fn restored(vars: impl Iterator<Item = (OsString, OsString)>, original: Option<&Option<OsString>>) -> impl Iterator<Item = (OsString, OsString)> {
    let overridden = original.is_some();
    let driver = original.and_then(Clone::clone).map(|v| (DRIVER.into(), v));
    vars.filter(move |(k, _)| !previous_marker(k) && !(overridden && k == DRIVER)).chain(driver)
}

pub(crate) fn inherited() -> impl Iterator<Item = (OsString, OsString)> {
    restored(std::env::vars_os(), Some(original()))
}

pub(crate) fn restore(command: &mut Command) {
    for (key, _) in std::env::vars_os().filter(|(k, _)| previous_marker(k)) { command.env_remove(key); }
    child_driver(command, original().as_deref(), false);
}

fn child_driver(command: &mut Command, previous: Option<&OsStr>, relaunch: bool) {
    if let Some(value) = previous { command.env(DRIVER, value); } else { command.env_remove(DRIVER); }
    if relaunch {
        let mut marker = OsString::new();
        if let Some(value) = previous { marker.push("="); marker.push(value); }
        command.env(MARKER, marker);
    } else { command.env_remove(MARKER); }
}

pub(crate) fn relaunch(command: &mut Command) {
    restore(command);
    child_driver(command, original().as_deref(), true);
}

pub(crate) fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    restore(&mut command);
    command
}

#[cfg(test)]
#[path = "../test/child_env.rs"]
mod tests;
