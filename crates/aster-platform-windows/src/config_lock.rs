use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create(true).truncate(false).open(path)
}

pub fn lock(path: &Path) -> io::Result<File> {
    aster_platform::config_lock::lock(open(path)?)
}

pub fn try_lock(path: &Path) -> io::Result<Option<File>> {
    aster_platform::config_lock::try_lock(open(path)?)
}

#[cfg(test)]
#[path = "../test/config_lock.rs"]
mod tests;
