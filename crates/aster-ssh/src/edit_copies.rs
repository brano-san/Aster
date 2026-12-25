use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const KEEP: Duration = Duration::from_secs(14 * 24 * 60 * 60);

#[cfg(target_os = "linux")]
fn user() -> io::Result<u32> {
    use std::os::unix::fs::MetadataExt;
    Ok(fs::metadata("/proc/self")?.uid())
}

pub fn directory() -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Ok(user) = user() { return std::env::temp_dir().join(format!("aster-edit-{user}")); }
    std::env::temp_dir().join("aster-edit")
}

pub fn check_private(dir: &Path) -> io::Result<()> {
    let info = dir.symlink_metadata()?;
    if !info.is_dir() { return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is not a directory", dir.display()))); }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        if info.mode() & 0o077 != 0 || info.uid() != user()? {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is not private", dir.display())));
        }
    }
    Ok(())
}

pub fn private_directory(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(dir)
    };
    #[cfg(not(unix))]
    let created = fs::create_dir(dir);
    match created {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        result => result?,
    }
    check_private(dir)
}

fn lock_file(dir: &Path) -> io::Result<File> {
    File::options().read(true).write(true).create(true).truncate(false).open(dir.join(".lock"))
}

pub(crate) fn hold(dir: &Path) -> io::Result<File> {
    private_directory(dir)?;
    let lock = lock_file(dir)?;
    match lock.lock_shared() {
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {}
        result => result?,
    }
    Ok(lock)
}

fn expired(folder: &Path, now: SystemTime) -> io::Result<bool> {
    let old = |info: &fs::Metadata| info.modified().is_ok_and(|time| now.duration_since(time).is_ok_and(|age| age > KEEP));
    let info = folder.symlink_metadata()?;
    if !info.is_dir() || !old(&info) { return Ok(false); }
    for entry in fs::read_dir(folder)? {
        let info = entry?.metadata()?;
        if !info.is_file() || !old(&info) { return Ok(false); }
    }
    Ok(true)
}

pub fn remove_old(dir: &Path, now: SystemTime) -> io::Result<()> {
    match check_private(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    }
    let lock = lock_file(dir)?;
    if lock.try_lock().is_err() { return Ok(()); }
    for entry in fs::read_dir(dir)?.flatten() {
        let numbered = entry.file_name().to_str().is_some_and(|name| name.parse::<u64>().is_ok());
        if numbered && expired(&entry.path(), now).unwrap_or(false) { let _ = fs::remove_dir_all(entry.path()); }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../test/edit_copies.rs"]
mod tests;
