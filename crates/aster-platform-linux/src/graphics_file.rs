use aster_platform::graphics_file::{invalid, read, temporary};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

pub fn load(path: &Path, remove: bool, limit: usize) -> io::Result<Vec<u8>> {
    if !path.is_absolute() { return Err(invalid()); }
    let path = path.canonicalize()?;
    if ["/dev","/proc","/sys"].iter().any(|dir| path.starts_with(dir)) { return Err(invalid()); }
    let parent = File::open(path.parent().ok_or_else(invalid)?)?;
    let directory = format!("/proc/self/fd/{}", parent.as_raw_fd());
    let name = path.file_name().ok_or_else(invalid)?;
    let entry = Path::new(&directory).join(name);
    let pinned = OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_NOFOLLOW).open(&entry)?;
    let info = pinned.metadata()?;
    if !info.is_file() || info.len() > limit as u64 { return Err(invalid()); }
    let fd = format!("/proc/self/fd/{}", pinned.as_raw_fd());
    let actual = std::fs::read_link(&fd)?;
    if actual != path { return Err(invalid()); }
    if remove && !temporary(&actual, &std::env::temp_dir().canonicalize()?) { return Err(invalid()); }
    let bytes = read(&File::open(fd)?, limit)?;
    if remove {
        let current = std::fs::symlink_metadata(&entry)?;
        if current.dev() != info.dev() || current.ino() != info.ino() { return Err(invalid()); }
        std::fs::remove_file(entry)?;
    }
    Ok(bytes)
}
