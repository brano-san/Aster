use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::process::Command;
use std::sync::OnceLock;

const DRIVER: &str = "LIBGL_ALWAYS_SOFTWARE";
static ORIGINAL: OnceLock<Option<OsString>> = OnceLock::new();

pub fn prepare_graphics(software: bool) {
    if software {
        ORIGINAL.get_or_init(|| std::env::var_os(DRIVER));
        std::env::set_var(DRIVER, "1");
    } else if let Some(previous) = ORIGINAL.get() {
        match previous {
            Some(value) => std::env::set_var(DRIVER, value),
            None => std::env::remove_var(DRIVER),
        }
    }
}

fn previous_marker(key: &OsStr) -> bool { key.as_bytes().starts_with(b"ASTER_PREVIOUS_") }

fn restored(vars: impl Iterator<Item = (OsString, OsString)>, original: Option<&Option<OsString>>) -> impl Iterator<Item = (OsString, OsString)> {
    let overridden = original.is_some();
    let driver = original.and_then(Clone::clone).map(|v| (DRIVER.into(), v));
    vars.filter(move |(k, _)| !previous_marker(k) && !(overridden && k == DRIVER)).chain(driver)
}

pub(crate) fn inherited() -> impl Iterator<Item = (OsString, OsString)> {
    restored(std::env::vars_os(), ORIGINAL.get())
}

pub(crate) fn restore(command: &mut Command) {
    for (key, _) in std::env::vars_os().filter(|(k, _)| previous_marker(k)) { command.env_remove(key); }
    if let Some(previous) = ORIGINAL.get() {
        if let Some(value) = previous { command.env(DRIVER, value); } else { command.env_remove(DRIVER); }
    }
}

pub(crate) fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    restore(&mut command);
    command
}

#[cfg(test)]
#[path = "../test/child_env.rs"]
mod tests;
