use russh_sftp::client::SftpSession;
use std::future::Future;
use std::path::{Path, PathBuf};
use crate::sftp::{exclusive_upload, file_is_missing, file_name, join, local_name, reserve_name, safe_name, until_cancelled, upload_create_error};
use tokio::io::AsyncWriteExt;
use crate::sftp_transfer::Transfer;
use crate::sftp_writes::Batch;
use crate::sftp_dirs::Directories;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
}

pub trait Progress: Send {
    fn advance(&mut self, done: u64, total: u64);
    fn finish(&mut self, done: u64) { self.advance(done, done); }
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
    walk(s, path, None).await
}

async fn walk(s: &SftpSession, path: &str, directories: Option<&Directories>) -> Result<Vec<(String, russh_sftp::client::fs::Metadata)>, String> {
    let mut pending = vec![(path.to_owned(), 0)];
    let mut budget = TreeBudget::default();
    budget.include(0, path.len())?;
    let mut entries = Vec::new();
    while !pending.is_empty() {
        let items = batch(&mut pending, |(path, depth)| async move {
            let meta = s.symlink_metadata(&path).await.map_err(|e| format!("{path}: {e}"))?;
            Ok((path, depth, meta))
        }).await?;
        for (path, depth, meta) in items.into_iter().flatten() {
            if meta.is_dir() && !meta.is_symlink() {
                let directory = match directories {
                    Some(owner) => owner.tree(&path).await,
                    None => s.read_dir(&path).await.map_err(|e| e.to_string()),
                }.map_err(|e| format!("{path}: {e}"))?;
                for entry in directory {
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
    }
    Ok(entries)
}

async fn batch<T, R, F: std::future::Future<Output = Result<R, String>>>(pending: &mut Vec<T>, fetch: impl Fn(T) -> F) -> Result<[Option<R>; 8], String> {
    let fetch = &fetch;
    let next = |item| async move {
        match item {
            Some(item) => fetch(item).await.map(Some),
            None => Ok(None),
        }
    };
    let [a, b, c, d, e, f, g, h] = std::array::from_fn(|_| pending.pop());
    let (a, b, c, d, e, f, g, h) = tokio::try_join!(next(a), next(b), next(c), next(d), next(e), next(f), next(g), next(h))?;
    Ok([a, b, c, d, e, f, g, h])
}

type LocalTree = Vec<(PathBuf, std::fs::Metadata)>;

async fn scan(path: &Path, cancel: Option<&CancellationToken>) -> Result<LocalTree, String> {
    let path = path.to_owned();
    crate::file_work::cancellable(cancel, move |stop| local_tree(&path, stop)).await
}

fn local_tree(path: &Path, stop: &CancellationToken) -> Result<LocalTree, String> {
    let mut pending = vec![(path.to_owned(), 0)];
    let mut budget = TreeBudget::default();
    budget.include(0, path.as_os_str().len())?;
    let mut entries = Vec::new();
    while let Some((path, depth)) = pending.pop() {
        if stop.is_cancelled() { return Err("cancelled".into()); }
        let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.is_dir() && !meta.is_symlink() {
            for entry in std::fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))? {
                if stop.is_cancelled() { return Err("cancelled".into()); }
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
    Ok(local_totals(&scan(path, None).await?))
}

fn local_totals(entries: &LocalTree) -> Size {
    let mut result = Size::default();
    for (_, meta) in entries {
        if meta.is_symlink() { continue; }
        if meta.is_dir() { result.dirs += 1; } else if meta.is_file() { result.files += 1; result.bytes = result.bytes.saturating_add(meta.len()); }
    }
    result
}

pub async fn remove(s: &SftpSession, path: &str) -> Result<Size, String> {
    remove_with_cancel(s, path, None, Batch::default(), None).await
}

pub(super) async fn remove_with_cancel(s: &SftpSession, path: &str, cancel: Option<&CancellationToken>, mut batch: Batch<'_>, directories: Option<&Directories>) -> Result<Size, String> {
    let mut result = Size::default();
    for (path, meta) in cancellable(cancel, walk(s, path, directories)).await?.into_iter().rev() {
        check_owner(cancel, result.files + result.dirs)?;
        if meta.is_dir() && !meta.is_symlink() {
            batch.apply(s.remove_dir(&path)).await.map_err(|e| format!("{path}: {e}"))?;
            result.dirs += 1;
        } else {
            batch.apply(s.remove_file(&path)).await.map_err(|e| format!("{path}: {e}"))?;
            result.files += 1;
            if !meta.is_symlink() { result.bytes = result.bytes.saturating_add(meta.size.unwrap_or(0)); }
        }
    }
    Ok(result)
}

pub async fn chmod(s: &SftpSession, path: &str, mode: u32, recursive: bool) -> Result<u64, String> {
    chmod_with_cancel(s, path, mode, recursive, None, Batch::default(), None).await
}

fn check_owner(cancel: Option<&CancellationToken>, count: u64) -> Result<(), String> {
    if cancel.is_some_and(CancellationToken::is_cancelled) { return Err(format!("cancelled after {count} changes")); }
    Ok(())
}

pub(super) async fn chmod_with_cancel(s: &SftpSession, path: &str, mode: u32, recursive: bool, cancel: Option<&CancellationToken>, mut batch: Batch<'_>, directories: Option<&Directories>) -> Result<u64, String> {
    let entries = if recursive { cancellable(cancel, walk(s, path, directories)).await? } else {
        vec![(path.to_owned(), s.symlink_metadata(path).await.map_err(|e| format!("{path}: {e}"))?)]
    };
    let mut count = 0;
    for (path, meta) in entries.into_iter().rev() {
        if meta.is_symlink() { continue; }
        check_owner(cancel, count)?;
        let mut attrs = russh_sftp::protocol::FileAttributes::empty();
        attrs.permissions = Some((meta.permissions.unwrap_or(0) & !0o7777) | (mode & 0o7777));
        batch.apply(s.set_metadata(&path, attrs)).await.map_err(|e| format!("{path}: {e}"))?;
        count += 1;
    }
    Ok(count)
}

pub async fn download(s: &SftpSession, remote: &str, into: &Path, progress: &mut dyn Progress) -> Result<PathBuf, String> {
    download_with_cancel(s, remote, into, progress, None, None).await
}

async fn cancellable<T>(cancel: Option<&CancellationToken>, task: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    if let Some(cancel) = cancel { until_cancelled(cancel, task).await } else { task.await }
}

fn check_names(entries: &[(String, russh_sftp::client::fs::Metadata)], windows: bool) -> Result<(), String> {
    let mut taken = std::collections::HashSet::new();
    let mut refused = entries.iter().skip(1).filter(|(_, meta)| !meta.is_symlink() && (meta.is_dir() || meta.is_regular())).filter_map(|(path, _)| {
        let name = file_name(path);
        if safe_name(name, windows) != name { return Some((path, "invalid name")); }
        let key = if windows { path.to_lowercase() } else { path.clone() };
        (!taken.insert(key)).then_some((path, "the name clashes with another one in its folder"))
    });
    let Some((path, reason)) = refused.next() else { return Ok(()) };
    let others = refused.count();
    Err(if others == 0 { format!("{path:?}: {reason}") } else { format!("{path:?}: {reason}, and {others} more names cannot be saved") })
}

pub(super) async fn download_with_cancel(s: &SftpSession, remote: &str, into: &Path, progress: &mut dyn Progress, cancel: Option<&CancellationToken>, directories: Option<&Directories>) -> Result<PathBuf, String> {
    let entries = cancellable(cancel, walk(s, remote, directories)).await?;
    check_names(&entries, cfg!(windows))?;
    let total = entries.iter().filter(|(_, meta)| meta.is_regular() && !meta.is_symlink())
        .try_fold(0u64, |sum, (_, meta)| meta.size.map(|size| sum.saturating_add(size)));
    tokio::fs::create_dir_all(into).await.map_err(|e| format!("{}: {e}", into.display()))?;
    let name = local_name(remote);
    if entries.first().is_some_and(|(_, meta)| meta.is_symlink()) { return Err(format!("{remote:?}: symbolic link")); }
    let directory = entries.first().is_some_and(|(_, meta)| meta.is_dir() && !meta.is_symlink());
    let into = into.to_owned();
    let root = crate::file_work::cancellable(cancel, move |stop| {
        reserve_name(&into, &name, directory, Some(stop)).map_err(|error| {
            if error.kind() == std::io::ErrorKind::Interrupted { "cancelled".to_owned() } else { format!("{}: {error}", into.display()) }
        })
    }).await?;
    let mut created = Vec::new();
    if directory { created.push((root.clone(), true)); }
    let result = async {
        let mut transfer = Transfer::new(progress, total);
        for (path, meta) in entries {
            if meta.is_symlink() { continue; }
            cancellable(cancel, async { Ok(()) }).await?;
            let relative = if path == remote { "" } else if remote == "." || remote.is_empty() { &path } else {
                path.strip_prefix(remote.trim_end_matches('/')).ok_or_else(|| format!("{path}: outside requested tree"))?.trim_start_matches('/')
            };
            let local = if relative.is_empty() { root.clone() } else { root.join(relative) };
            if meta.is_dir() {
                if relative.is_empty() && directory { continue; }
                tokio::fs::create_dir(&local).await.map_err(|e| format!("{}: {e}", local.display()))?;
                created.push((local, true));
            } else if meta.is_regular() {
                let mut from = s.open(&path).await.map_err(|e| format!("{path}: {e}"))?;
                let mut to = tokio::fs::OpenOptions::new().write(true).create_new(true).open(&local).await.map_err(|e| format!("{}: {e}", local.display()))?;
                created.push((local.clone(), false));
                let copied = cancellable(cancel, async {
                    transfer.copy(&mut from, &mut to, meta.size).await.map_err(|e| format!("{path} -> {}: {e}", local.display()))?;
                    to.shutdown().await.map_err(|e| format!("{path} -> {}: {e}", local.display()))
                }).await;
                if copied.is_err() { let _ = to.shutdown().await; }
                copied?;
            }
        }
        transfer.finish();
        Ok(())
    }.await;
    if let Err(error) = result {
        let mut cleanup_error = None;
        for (path, dir) in created.into_iter().rev() {
            let result = if dir { tokio::fs::remove_dir(&path).await } else { tokio::fs::remove_file(&path).await };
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

pub(super) async fn upload_with_cancel(s: &SftpSession, local: &Path, into: &str, progress: &mut dyn Progress, cancel: Option<&CancellationToken>) -> Result<String, String> {
    let name = local.file_name().ok_or_else(|| format!("{}: missing name", local.display()))?.to_string_lossy();
    let root = join(into, &name);
    upload_tree(s, local, &root, progress, cancel, false).await?;
    Ok(root)
}

pub(super) async fn upload_reserved(s: &SftpSession, local: &Path, root: &str, progress: &mut dyn Progress, cancel: &CancellationToken) -> Result<(), String> {
    upload_tree(s, local, root, progress, Some(cancel), true).await
}

async fn upload_tree(s: &SftpSession, local: &Path, root: &str, progress: &mut dyn Progress, cancel: Option<&CancellationToken>, reserved: bool) -> Result<(), String> {
    let mut created = Vec::new();
    if reserved { created.push((root.to_owned(), true)); }
    let result = async {
        let entries = scan(local, cancel).await?;
        if entries.first().is_none_or(|(_, meta)| meta.is_symlink() || reserved && !meta.is_dir()) {
            return Err(format!("{}: symbolic link or changed upload root", local.display()));
        }
        let mut transfer = Transfer::new(progress, Some(local_totals(&entries).bytes));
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
                    transfer.copy(&mut from, &mut to, Some(meta.len())).await.map_err(|e| format!("{} -> {remote}: {e}", path.display()))?;
                    to.shutdown().await.map_err(|e| format!("{} -> {remote}: {e}", path.display()))
                }).await;
                if copied.is_err() { let _ = to.shutdown().await; }
                copied?;
            }
        }
        transfer.finish();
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
