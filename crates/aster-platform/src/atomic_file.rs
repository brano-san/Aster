use crate::Platform;
use std::fs::{self, Permissions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub fn write<P: Platform>(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace::<P>(path, bytes, None, |temp| fs::rename(temp, path))
}

pub fn replace<P: Platform>(path: &Path, bytes: &[u8], permissions: Option<&Permissions>, install: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    replace_with::<P>(path, permissions, |file| file.write_all(bytes), install)
}

pub fn replace_with<P: Platform>(path: &Path, permissions: Option<&Permissions>, write: impl FnOnce(&mut fs::File) -> io::Result<()>, install: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_extension(format!("{}.{nonce}.{sequence}.tmp", std::process::id()));
    let mut file = P::create_private_file(&temp)?;
    let result = (|| {
        if let Some(permissions) = permissions { file.set_permissions(permissions.clone())?; }
        write(&mut file)?;
        file.sync_all()
    })();
    drop(file);
    let result = result.and_then(|()| install(&temp));
    if result.is_err() { let _ = fs::remove_file(temp); }
    result
}
