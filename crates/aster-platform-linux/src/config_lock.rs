use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub fn lock(path: &Path) -> io::Result<File> {
    aster_platform::config_lock::lock(open(path)?)
}

pub fn try_lock(path: &Path) -> io::Result<Option<File>> {
    aster_platform::config_lock::try_lock(open(path)?)
}

fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(path)
}

#[cfg(test)]
#[path = "../test/config_lock.rs"]
mod tests;
