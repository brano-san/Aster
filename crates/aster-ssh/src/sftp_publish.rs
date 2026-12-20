use tokio_util::sync::CancellationToken;
use crate::sftp::{file_is_missing, file_name, join, parent};
use russh_sftp::client::{error::Error, fs::File, SftpSession};
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use tokio::io::AsyncWriteExt;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum SaveRisk { Unchanged, Busy, Incomplete, Indeterminate }

#[derive(Debug)]
pub(super) struct SaveError {
    pub message: String,
    pub risk: SaveRisk,
}

impl From<String> for SaveError {
    fn from(message: String) -> Self { Self { message, risk: SaveRisk::Unchanged } }
}

pub(super) fn uncertain(error: &Error) -> bool {
    match error {
        Error::Status(s) => matches!(s.status_code, StatusCode::ConnectionLost | StatusCode::NoConnection),
        Error::Limited(_) => false,
        _ => true,
    }
}

pub(super) fn mutation_error(path: &str, error: Error) -> SaveError {
    if uncertain(&error) {
        SaveError { message: format!("{path}: {error}. Remote state unknown, check the file before retrying"), risk: SaveRisk::Indeterminate }
    } else {
        format!("{path}: {error}").into()
    }
}

fn sibling(remote: &str, role: &str, nonce: u32) -> String {
    join(&parent(remote), &format!(".{}.aster-{role}-{nonce:08x}", file_name(remote)))
}

fn random_sibling(remote: &str, role: &str) -> Result<String, String> {
    Ok(sibling(remote, role, getrandom::u32().map_err(|e| e.to_string())?))
}

async fn metadata(session: &SftpSession, path: &str) -> Result<Option<FileAttributes>, String> {
    match session.symlink_metadata(path).await {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if file_is_missing(&e) => Ok(None),
        Err(e) => Err(format!("{path}: {e}")),
    }
}

fn ensure_writable(remote: &str, attrs: &FileAttributes) -> Result<(), String> {
    if !attrs.is_regular() { return Err(format!("{remote} is not a regular file")); }
    if attrs.permissions.is_some_and(|mode| mode & 0o222 == 0) { return Err(format!("{remote}: permission denied")); }
    Ok(())
}

fn check_target(remote: &str, old: Option<&FileAttributes>, current: Option<&FileAttributes>) -> Result<(), String> {
    let stamp = |attrs: &FileAttributes| (attrs.uid, attrs.size, attrs.mtime, attrs.permissions);
    if old.map(stamp) != current.map(stamp) { return Err(format!("{remote}: target changed during upload")); }
    Ok(())
}

async fn install(session: &SftpSession, cancel: &CancellationToken, temp: &str, remote: &str, original: Option<&FileAttributes>) -> Result<bool, SaveError> {
    let old = metadata(session, remote).await?;
    check_target(remote, original, old.as_ref())?;
    if let Some(meta) = &old {
        ensure_writable(remote, meta)?;
        if let Some(mode) = meta.permissions {
            let mut attrs = FileAttributes::empty();
            attrs.permissions = Some(mode & 0o7777);
            session.set_metadata(temp, attrs).await.map_err(|e| format!("{temp}: {e}"))?;
        }
    }
    if cancel.is_cancelled() { return Err("cancelled".to_owned().into()); }
    if old.is_some() {
        match session.posix_rename(temp, remote).await {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(e) => return Err(mutation_error(&format!("{temp} -> {remote}"), e)),
        }
        if cancel.is_cancelled() { return Err("cancelled".to_owned().into()); }
    }
    match session.rename(temp, remote).await {
        Ok(()) => return Ok(true),
        Err(Error::Status(s)) if old.is_some() && matches!(s.status_code, StatusCode::Failure | StatusCode::PermissionDenied) => {}
        Err(e) => return Err(mutation_error(&format!("{temp} -> {remote}"), e)),
    }
    let mut attempts = 0;
    let backup = loop {
        if cancel.is_cancelled() { return Err("cancelled".to_owned().into()); }
        attempts += 1;
        if attempts > 32 { return Err("too many backup name collisions".to_owned().into()); }
        let candidate = random_sibling(remote, "backup")?;
        if metadata(session, &candidate).await?.is_none() { break candidate; }
    };
    if cancel.is_cancelled() { return Err("cancelled".to_owned().into()); }
    let current = metadata(session, remote).await?;
    check_target(remote, original, current.as_ref())?;
    if let Some(attrs) = current.as_ref() { ensure_writable(remote, attrs)?; }
    if cancel.is_cancelled() { return Err("cancelled".to_owned().into()); }
    session.rename(remote, &backup).await.map_err(|e| mutation_error(&format!("{remote} -> {backup}"), e))?;
    if let Err(e) = session.rename(temp, remote).await {
        if uncertain(&e) { return Err(mutation_error(&format!("{temp} -> {remote}, backup: {backup}"), e)); }
        if let Err(restore) = session.rename(&backup, remote).await {
            return Err(SaveError { message: format!("{temp} -> {remote}: {e}; {backup} -> {remote}: {restore}"), risk: SaveRisk::Indeterminate });
        }
        return Err(format!("{temp} -> {remote}: {e}").into());
    }
    if let Err(e) = session.remove_file(&backup).await { tracing::warn!("saved {remote}, could not remove backup {backup}: {e}"); }
    Ok(false)
}

async fn write_and_close(mut file: File, path: &str, cancel: Option<&CancellationToken>, write: impl AsyncFnOnce(&mut File) -> Result<(), String>) -> Result<(), String> {
    let written = match cancel {
        Some(cancel) => crate::sftp::until_cancelled(cancel, write(&mut file)).await,
        None => write(&mut file).await,
    };
    written.and(file.shutdown().await.map_err(|e| format!("{path}: {e}")))
}

async fn in_place<T>(session: &SftpSession, remote: &str, expected: Option<&FileAttributes>, cancel: &CancellationToken, source: T, prepare: impl AsyncFnOnce(T) -> Result<T, String>, write: impl AsyncFnOnce(T, &mut File) -> Result<(), String>) -> Result<bool, SaveError> {
    let source = crate::sftp::until_cancelled(cancel, prepare(source)).await?;
    let original = metadata(session, remote).await?;
    check_target(remote, expected, original.as_ref())?;
    if cancel.is_cancelled() { return Err("cancelled".to_owned().into()); }
    let file = match original {
        Some(attrs) => {
            ensure_writable(remote, &attrs)?;
            let mut file = session.open_with_flags(remote, OpenFlags::WRITE).await.map_err(|e| mutation_error(remote, e))?;
            let mut size = FileAttributes::empty();
            size.size = Some(0);
            let truncate = async {
                let current = metadata(session, remote).await?;
                check_target(remote, Some(&attrs), current.as_ref())?;
                if cancel.is_cancelled() { return Err("cancelled".to_owned().into()); }
                file.set_metadata(size).await.map_err(|e| mutation_error(&format!("{remote}: cannot truncate"), e))
            }.await;
            if let Err(error) = truncate {
                let _ = file.shutdown().await;
                return Err(error);
            }
            file
        }
        None => session.open_with_flags(remote, OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE).await.map_err(|e| mutation_error(remote, e))?,
    };
    write_and_close(file, remote, None, async |target| write(source, target).await).await.map_err(|error| SaveError {
        message: format!("The remote file may be incomplete: {error}"), risk: SaveRisk::Incomplete,
    })?;
    tracing::warn!("saved {remote} in place without atomic replacement");
    Ok(false)
}

pub(super) struct EditBase {
    attrs: FileAttributes,
    bytes: tokio::fs::File,
    incomplete: bool,
}

impl EditBase {
    pub fn new(attrs: FileAttributes, bytes: tokio::fs::File) -> Self {
        Self { attrs, bytes, incomplete: false }
    }

    pub async fn advance(&mut self, session: &SftpSession, remote: &str, bytes: tokio::fs::File, incomplete: bool) -> Result<(), String> {
        self.attrs = metadata(session, remote).await?.ok_or_else(|| format!("{remote}: target disappeared after upload"))?;
        self.bytes = bytes;
        self.incomplete = incomplete;
        Ok(())
    }

    async fn verify(&mut self, session: &SftpSession, remote: &str, old: Option<&FileAttributes>, cancel: &CancellationToken) -> Result<(), String> {
        use tokio::io::{AsyncReadExt, AsyncSeekExt};
        let conflict = || format!("{remote}: target changed since download");
        check_target(remote, Some(&self.attrs), old).map_err(|_| conflict())?;
        if cancel.is_cancelled() { return Err("cancelled".to_owned()); }
        self.bytes.rewind().await.map_err(|e| e.to_string())?;
        let mut current = session.open(remote).await.map_err(|e| format!("{remote}: {e}"))?;
        let mut actual = vec![0; crate::sftp_transfer::CHUNK];
        let mut expected = vec![0; actual.len()];
        let compare = crate::sftp::until_cancelled(cancel, async {
            loop {
                let n = current.read(&mut actual).await.map_err(|e| format!("{remote}: {e}"))?;
                if n == 0 { return Ok(self.incomplete || self.bytes.read(&mut expected[..1]).await.map_err(|e| e.to_string())? == 0); }
                if let Err(e) = self.bytes.read_exact(&mut expected[..n]).await {
                    if e.kind() == std::io::ErrorKind::UnexpectedEof { return Ok(false); }
                    return Err(e.to_string());
                }
                if expected[..n] != actual[..n] { return Ok(false); }
            }
        }).await;
        current.shutdown().await.map_err(|e| format!("{remote}: {e}"))?;
        if !compare? { return Err(conflict()); }
        Ok(())
    }
}

#[cfg(test)]
pub(super) async fn publish(session: &SftpSession, remote: &str, cancel: &CancellationToken, write: impl AsyncFnOnce(&mut File) -> Result<(), String>) -> Result<bool, SaveError> {
    publish_from(session, remote, cancel, None, (), async |()| Ok(()), async |(), target| write(target).await).await
}

pub(super) async fn publish_from<T>(session: &SftpSession, remote: &str, cancel: &CancellationToken, base: Option<&mut EditBase>, source: T, prepare: impl AsyncFnOnce(T) -> Result<T, String>, write: impl AsyncFnOnce(T, &mut File) -> Result<(), String>) -> Result<bool, SaveError> {
    let old = metadata(session, remote).await?;
    if let Some(base) = base { base.verify(session, remote, old.as_ref(), cancel).await?; }
    if let Some(attrs) = &old { ensure_writable(remote, attrs)?; }
    let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
    let mut attempts = 0;
    let (temp, file) = loop {
        if cancel.is_cancelled() { return Err("cancelled".to_owned().into()); }
        attempts += 1;
        if attempts > 32 { return Err("too many temporary name collisions".to_owned().into()); }
        let path = random_sibling(remote, "upload")?;
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(if old.is_some() { 0o600 } else { 0o666 });
        match session.open_with_flags_and_attributes(&path, flags, attrs).await {
            Ok(file) => break (path, file),
            Err(Error::Status(s)) if s.status_code == StatusCode::PermissionDenied => return in_place(session, remote, old.as_ref(), cancel, source, prepare, write).await,
            Err(e) => {
                if uncertain(&e) { return Err(mutation_error(&path, e)); }
                if metadata(session, &path).await?.is_none() { return Err(format!("{path}: {e}").into()); }
            }
        }
    };
    let mut installed = false;
    let result = async {
        if let Some(owner) = old.as_ref().and_then(|attrs| attrs.uid) {
            let created = metadata(session, &temp).await?;
            if created.and_then(|attrs| attrs.uid).is_some_and(|uid| uid != owner) {
                let mut file = file;
                file.shutdown().await.map_err(|e| format!("{temp}: {e}"))?;
                return in_place(session, remote, old.as_ref(), cancel, source, prepare, write).await;
            }
        }
        write_and_close(file, &temp, Some(cancel), async |target| write(source, target).await).await?;
        let atomic = install(session, cancel, &temp, remote, old.as_ref()).await?;
        installed = true;
        Ok(atomic)
    }.await;
    if !installed && !result.as_ref().is_err_and(|e: &SaveError| e.risk == SaveRisk::Indeterminate) {
        if let Err(cleanup) = session.remove_file(&temp).await {
            if !file_is_missing(&cleanup) {
                if let Err(mut error) = result {
                    error.message.push_str(&format!("; {temp}: {cleanup}"));
                    return Err(error);
                }
                tracing::warn!("saved {remote}, could not remove temporary file {temp}: {cleanup}");
            }
        }
    }
    result
}

#[cfg(test)]
#[path = "../test/sftp_publish.rs"]
mod tests;
