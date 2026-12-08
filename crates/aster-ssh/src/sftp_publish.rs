use crate::sftp::{file_is_missing, file_name, join, parent};
use russh_sftp::client::{error::Error, fs::File, SftpSession};
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use tokio::io::AsyncWriteExt;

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

async fn install(session: &SftpSession, temp: &str, remote: &str) -> Result<(), String> {
    let old = metadata(session, remote).await?;
    if let Some(meta) = &old {
        if !meta.is_regular() { return Err(format!("{remote} is not a regular file")); }
        if let Some(mode) = meta.permissions {
            let mut attrs = FileAttributes::empty();
            attrs.permissions = Some(mode & 0o7777);
            session.set_metadata(temp, attrs).await.map_err(|e| format!("{temp}: {e}"))?;
        }
    }
    match session.rename(temp, remote).await {
        Ok(()) => return Ok(()),
        Err(Error::Status(s)) if old.is_some() && matches!(s.status_code, StatusCode::Failure | StatusCode::PermissionDenied) => {}
        Err(e) => return Err(format!("{temp} -> {remote}: {e}")),
    }
    let backup = loop {
        let candidate = random_sibling(remote, "backup")?;
        if metadata(session, &candidate).await?.is_none() { break candidate; }
    };
    session.rename(remote, &backup).await.map_err(|e| format!("{remote} -> {backup}: {e}"))?;
    if let Err(e) = session.rename(temp, remote).await {
        if let Err(restore) = session.rename(&backup, remote).await {
            return Err(format!("{temp} -> {remote}: {e}; {backup} -> {remote}: {restore}"));
        }
        return Err(format!("{temp} -> {remote}: {e}"));
    }
    session.remove_file(&backup).await.map_err(|e| format!("{backup}: {e}"))
}

pub(super) async fn publish(session: &SftpSession, remote: &str, write: impl AsyncFnOnce(&mut File) -> Result<(), String>) -> Result<(), String> {
    let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
    let (temp, mut file) = loop {
        let path = random_sibling(remote, "upload")?;
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(0o600);
        match session.open_with_flags_and_attributes(&path, flags, attrs).await {
            Ok(file) => break (path, file),
            Err(e) => {
                if metadata(session, &path).await?.is_none() { return Err(format!("{path}: {e}")); }
            }
        }
    };
    let written = write(&mut file).await;
    let closed = file.shutdown().await.map_err(|e| format!("{temp}: {e}"));
    drop(file);
    let result = match written.and(closed) {
        Ok(()) => install(session, &temp, remote).await,
        Err(e) => Err(e),
    };
    if let Err(error) = result {
        if let Err(cleanup) = session.remove_file(&temp).await {
            if !file_is_missing(&cleanup) { return Err(format!("{error}; {temp}: {cleanup}")); }
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../test/sftp_publish.rs"]
mod tests;
