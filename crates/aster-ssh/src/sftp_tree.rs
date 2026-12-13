use russh_sftp::client::SftpSession;
use std::future::Future;
use std::path::{Path, PathBuf};
use crate::sftp::{exclusive_upload, file_is_missing, join, local_name, reserve_name, until_cancelled, upload_create_error};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
}

pub trait Progress: Send {
    fn advance(&mut self, done: u64, total: u64);
}

impl<F: FnMut(u64, u64) + Send> Progress for F {
    fn advance(&mut self, done: u64, total: u64) { self(done, total); }
}

#[derive(Default)]
struct TreeBudget {
    count: usize,
    bytes: usize,
}

impl TreeBudget {
    fn include(&mut self, depth: usize, length: usize) -> Result<(), String> {
        self.count += 1;
        self.bytes = self.bytes.saturating_add(length);
        if depth > 64 || self.count > 100_000 || self.bytes > 32 * 1024 * 1024 {
            return Err("file tree limit exceeded".into());
        }
        Ok(())
    }
}

async fn remote_tree(s: &SftpSession, path: &str) -> Result<Vec<(String, russh_sftp::client::fs::Metadata)>, String> {
    let mut pending = vec![(path.to_owned(), 0)];
    let mut budget = TreeBudget::default();
    budget.include(0, path.len())?;
    let mut entries = Vec::new();
    while let Some((path, depth)) = pending.pop() {
        let meta = s.symlink_metadata(&path).await.map_err(|e| format!("{path}: {e}"))?;
        if meta.is_dir() && !meta.is_symlink() {
            for entry in s.read_dir(&path).await.map_err(|e| format!("{path}: {e}"))? {
                let name = entry.file_name();
                if name == "." || name == ".." { continue; }
                if !crate::sftp::remote_component(&name) { return Err(format!("{path}: invalid entry name {name:?}")); }
                let child = join(&path, &name);
                budget.include(depth + 1, child.len())?;
                pending.push((child, depth + 1));
            }
        }
        entries.push((path, meta));
    }
    Ok(entries)
}

fn local_tree(path: &Path) -> Result<Vec<(PathBuf, std::fs::Metadata)>, String> {
    let mut pending = vec![(path.to_owned(), 0)];
    let mut budget = TreeBudget::default();
    budget.include(0, path.as_os_str().len())?;
    let mut entries = Vec::new();
    while let Some((path, depth)) = pending.pop() {
        let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.is_dir() && !meta.is_symlink() {
            for entry in std::fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))? {
                let child = entry.map_err(|e| format!("{}: {e}", path.display()))?.path();
                budget.include(depth + 1, child.as_os_str().len())?;
                pending.push((child, depth + 1));
            }
        }
        entries.push((path, meta));
    }
    Ok(entries)
}

pub async fn size(s: &SftpSession, path: &str) -> Result<Size, String> {
    Ok(remote_size(&remote_tree(s, path).await?))
}

fn remote_size(entries: &[(String, russh_sftp::client::fs::Metadata)]) -> Size {
    let mut result = Size::default();
    for (_, meta) in entries {
        if meta.is_symlink() { continue; }
        if meta.is_dir() { result.dirs += 1; } else if meta.is_regular() { result.files += 1; result.bytes = result.bytes.saturating_add(meta.size.unwrap_or(0)); }
    }
    result
}

pub async fn local_size(path: &Path) -> Result<Size, String> {
    let mut result = Size::default();
    for (_, meta) in local_tree(path)? {
        if meta.is_symlink() { continue; }
        if meta.is_dir() { result.dirs += 1; } else if meta.is_file() { result.files += 1; result.bytes = result.bytes.saturating_add(meta.len()); }
    }
    Ok(result)
}

pub async fn remove(s: &SftpSession, path: &str) -> Result<Size, String> {
    let mut result = Size::default();
    for (path, meta) in remote_tree(s, path).await?.into_iter().rev() {
        if meta.is_dir() && !meta.is_symlink() {
            s.remove_dir(&path).await.map_err(|e| format!("{path}: {e}"))?;
            result.dirs += 1;
        } else {
            s.remove_file(&path).await.map_err(|e| format!("{path}: {e}"))?;
            result.files += 1;
            if !meta.is_symlink() { result.bytes = result.bytes.saturating_add(meta.size.unwrap_or(0)); }
        }
    }
    Ok(result)
}

pub async fn chmod(s: &SftpSession, path: &str, mode: u32, recursive: bool) -> Result<u64, String> {
    let entries = if recursive { remote_tree(s, path).await? } else {
        vec![(path.to_owned(), s.symlink_metadata(path).await.map_err(|e| format!("{path}: {e}"))?)]
    };
    let mut count = 0;
    for (path, meta) in entries.into_iter().rev() {
        if meta.is_symlink() { continue; }
        let mut attrs = russh_sftp::protocol::FileAttributes::empty();
        attrs.permissions = Some((meta.permissions.unwrap_or(0) & !0o7777) | (mode & 0o7777));
        s.set_metadata(&path, attrs).await.map_err(|e| format!("{path}: {e}"))?;
        count += 1;
    }
    Ok(count)
}

async fn copy<R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(from: &mut R, to: &mut W, progress: &mut dyn Progress, done: &mut u64, total: u64) -> std::io::Result<()> {
    let mut buf = vec![0; 64 * 1024];
    loop {
        let n = from.read(&mut buf).await?;
        if n == 0 { break; }
        to.write_all(&buf[..n]).await?;
        *done = done.saturating_add(n as u64);
        progress.advance(*done, total);
    }
    to.shutdown().await
}

pub async fn download(s: &SftpSession, remote: &str, into: &Path, progress: &mut dyn Progress) -> Result<PathBuf, String> {
    download_with_cancel(s, remote, into, progress, None).await
}

async fn cancellable<T>(cancel: Option<&Notify>, task: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    if let Some(cancel) = cancel { until_cancelled(cancel, task).await } else { task.await }
}

pub(super) async fn download_with_cancel(s: &SftpSession, remote: &str, into: &Path, progress: &mut dyn Progress, cancel: Option<&Notify>) -> Result<PathBuf, String> {
    let entries = cancellable(cancel, remote_tree(s, remote)).await?;
    let total = remote_size(&entries).bytes;
    std::fs::create_dir_all(into).map_err(|e| format!("{}: {e}", into.display()))?;
    let name = local_name(remote);
    if entries.first().is_some_and(|(_, meta)| meta.is_symlink()) { return Err(format!("{remote:?}: symbolic link")); }
    let directory = entries.first().is_some_and(|(_, meta)| meta.is_dir() && !meta.is_symlink());
    let root = reserve_name(into, &name, directory, cancel).map_err(|error| {
        if error.kind() == std::io::ErrorKind::Interrupted { "cancelled".to_owned() } else { format!("{}: {error}", into.display()) }
    })?;
    let mut created = Vec::new();
    if directory { created.push((root.clone(), true)); }
    let result = async {
        let mut done = 0;
        for (path, meta) in entries {
            if meta.is_symlink() { continue; }
            cancellable(cancel, async { Ok(()) }).await?;
            let relative = if path == remote { "" } else if remote == "." || remote.is_empty() { &path } else {
                path.strip_prefix(remote.trim_end_matches('/')).ok_or_else(|| format!("{path}: outside requested tree"))?.trim_start_matches('/')
            };
            if !relative.is_empty() && relative.split('/').any(|part| local_name(part) != part) { return Err(format!("{path:?}: invalid name")); }
            let local = if relative.is_empty() { root.clone() } else { root.join(relative) };
            if meta.is_dir() {
                if relative.is_empty() && directory { continue; }
                std::fs::create_dir(&local).map_err(|e| format!("{}: {e}", local.display()))?;
                created.push((local, true));
            } else if meta.is_regular() {
                let mut from = s.open(&path).await.map_err(|e| format!("{path}: {e}"))?;
                let mut to = tokio::fs::OpenOptions::new().write(true).create_new(true).open(&local).await.map_err(|e| format!("{}: {e}", local.display()))?;
                created.push((local.clone(), false));
                let copied = cancellable(cancel, async {
                    copy(&mut from, &mut to, progress, &mut done, total).await.map_err(|e| format!("{path} -> {}: {e}", local.display()))
                }).await;
                if copied.is_err() { let _ = to.shutdown().await; }
                copied?;
            }
        }
        Ok(())
    }.await;
    if let Err(error) = result {
        let mut cleanup_error = None;
        for (path, dir) in created.into_iter().rev() {
            let result = if dir { std::fs::remove_dir(&path) } else { std::fs::remove_file(&path) };
            if let Err(e) = result {
                if e.kind() != std::io::ErrorKind::NotFound {
                    cleanup_error.get_or_insert_with(|| format!("{}: {e}", path.display()));
                }
            }
        }
        if let Some(cleanup) = cleanup_error {
            return Err(format!("{error}; cleanup failed: {cleanup}"));
        }
        return Err(error);
    }
    Ok(root)
}

pub async fn upload(s: &SftpSession, local: &Path, into: &str, progress: &mut dyn Progress) -> Result<String, String> {
    upload_with_cancel(s, local, into, progress, None).await
}

pub(super) async fn upload_with_cancel(s: &SftpSession, local: &Path, into: &str, progress: &mut dyn Progress, cancel: Option<&Notify>) -> Result<String, String> {
    let name = local.file_name().ok_or_else(|| format!("{}: missing name", local.display()))?.to_string_lossy();
    let root = join(into, &name);
    upload_tree(s, local, &root, progress, cancel, false).await?;
    Ok(root)
}

pub(super) async fn upload_reserved(s: &SftpSession, local: &Path, root: &str, progress: &mut dyn Progress, cancel: &Notify) -> Result<(), String> {
    upload_tree(s, local, root, progress, Some(cancel), true).await
}

async fn upload_tree(s: &SftpSession, local: &Path, root: &str, progress: &mut dyn Progress, cancel: Option<&Notify>, reserved: bool) -> Result<(), String> {
    let mut created = Vec::new();
    if reserved { created.push((root.to_owned(), true)); }
    let result = async {
        let entries = local_tree(local)?;
        let total = entries.iter().filter(|(_, meta)| meta.is_file()).map(|(_, meta)| meta.len()).fold(0, u64::saturating_add);
        let mut done = 0;
        for (path, meta) in entries {
            if meta.is_symlink() { continue; }
            cancellable(cancel, async { Ok(()) }).await?;
            if reserved && path == local { continue; }
            let mut remote = root.to_owned();
            for part in path.strip_prefix(local).map_err(|e| format!("{}: {e}", path.display()))?.components() { remote = join(&remote, &part.as_os_str().to_string_lossy()); }
            if meta.is_dir() {
                if let Err(error) = s.create_dir(&remote).await {
                    return Err(upload_create_error(s, &remote, error).await);
                }
                created.push((remote, true));
            } else if meta.is_file() {
                let mut from = tokio::fs::File::open(&path).await.map_err(|e| format!("{}: {e}", path.display()))?;
                let mut to = exclusive_upload(s, &remote).await?;
                created.push((remote.clone(), false));
                let copied = cancellable(cancel, async {
                    copy(&mut from, &mut to, progress, &mut done, total).await.map_err(|e| format!("{} -> {remote}: {e}", path.display()))
                }).await;
                if copied.is_err() { let _ = to.shutdown().await; }
                copied?;
            }
        }
        Ok(())
    }.await;
    if let Err(error) = result {
        let mut cleanup_error = None;
        for (path, dir) in created.into_iter().rev() {
            let result = if dir { s.remove_dir(&path).await } else { s.remove_file(&path).await };
            if let Err(e) = result {
                if !file_is_missing(&e) { cleanup_error.get_or_insert_with(|| format!("{path}: {e}")); }
            }
        }
        if let Some(cleanup) = cleanup_error {
            return Err(format!("{error}; cleanup failed: {cleanup}"));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../test/sftp_tree.rs"]
mod tests;
