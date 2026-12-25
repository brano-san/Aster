use super::{unique, vacant, Entry};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const PUBLISHING: &str = "publishing-v1.json";
const COMPLETE: &str = "complete-v1.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Replacement {
    name: String,
    backup: String,
    previous: Option<[u8; 32]>,
    next: [u8; 32],
}

fn ambiguous(path: &Path) -> io::Error {
    io::Error::other(format!("unverified update state at {}", path.display()))
}

fn generated(name: &str, suffix: &str) -> bool {
    name.strip_prefix("aster-").and_then(|n| n.strip_suffix(suffix))
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn unpublished(name: &str) -> bool {
    name == "operation" || generated(name, ".new") || aster_platform::atomic_file::is_temp(name, "publishing-v1")
}

fn abandoned(work: &Path, now: SystemTime) -> io::Result<bool> {
    if !generated(&name(work)?, ".update") { return Ok(false); }
    let meta = work.symlink_metadata()?;
    if !meta.is_dir() || !aster_platform::atomic_file::is_stale(&meta, now) { return Ok(false); }
    for entry in fs::read_dir(work)? {
        let entry = entry?;
        let name = entry.file_name();
        if !entry.file_type()?.is_file() || !name.to_str().is_some_and(|name| unpublished(name) || matches!(name, PUBLISHING | COMPLETE)) { return Ok(false); }
    }
    Ok(true)
}

pub(super) fn remove_abandoned(dir: &Path, now: SystemTime) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if abandoned(&path, now).unwrap_or(false) {
            if let Err(error) = fs::remove_dir_all(&path) { tracing::warn!("update folder retained at {}: {error}", path.display()); }
        }
    }
    Ok(())
}

fn digest(path: &Path) -> io::Result<Option<[u8; 32]>> {
    if vacant(path) { return Ok(None); }
    if !path.symlink_metadata()?.is_file() { return Err(ambiguous(path)); }
    let mut source = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let n = source.read(&mut buffer)?;
        if n == 0 { return Ok(Some(hash.finalize().into())); }
        hash.update(&buffer[..n]);
    }
}

fn name(path: &Path) -> io::Result<String> {
    path.file_name().and_then(|value| value.to_str()).map(str::to_owned).ok_or_else(|| ambiguous(path))
}

pub(super) fn prepare(work: &Path, entries: &[Entry<'_>]) -> io::Result<()> {
    let mut plan = Vec::new();
    for entry in entries {
        let file = name(&entry.live)?;
        if plan.iter().any(|other: &Replacement| other.name == file) { return Err(ambiguous(&entry.live)); }
        plan.push(Replacement {
            name: file, backup: name(&entry.staged.with_extension("backup"))?,
            previous: digest(&entry.live)?, next: Sha256::digest(entry.bytes).into(),
        });
    }
    let bytes = serde_json::to_vec(&plan).map_err(io::Error::other)?;
    aster_platform::atomic_file::write::<crate::Native>(&work.join(PUBLISHING), &bytes)
}

pub(super) fn complete(work: &Path) -> io::Result<()> {
    fs::rename(work.join(PUBLISHING), work.join(COMPLETE))
}

fn read_record(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > limit { return Err(ambiguous(path)); }
    fs::read(path)
}

fn verify_and_repair(work: &Path, targets: &[PathBuf]) -> io::Result<()> {
    let publishing = work.join(PUBLISHING);
    let complete = work.join(COMPLETE);
    let committed = !vacant(&complete);
    if committed && !vacant(&publishing) { return Err(ambiguous(work)); }
    if !committed && vacant(&publishing) {
        for entry in fs::read_dir(work)? {
            let path = entry?.path();
            if !path.symlink_metadata()?.is_file() || !unpublished(&name(&path)?) {
                return Err(ambiguous(work));
            }
        }
        return Ok(());
    }
    let bytes = read_record(if committed { &complete } else { &publishing }, 65536)?;
    let plan: Vec<Replacement> = serde_json::from_slice(&bytes).map_err(|_| ambiguous(work))?;
    if plan.is_empty() || plan.len() != targets.len() { return Err(ambiguous(work)); }
    let mut changes = Vec::new();
    let mut all_new = true;
    for (index, item) in plan.iter().enumerate() {
        let live = targets.iter().find(|path| path.file_name() == Some(item.name.as_ref())).ok_or_else(|| ambiguous(work))?;
        if !generated(&item.backup, ".backup") || plan[..index].iter().any(|other| other.name == item.name || other.backup == item.backup) {
            return Err(ambiguous(work));
        }
        let backup = work.join(&item.backup);
        let saved = digest(&backup)?;
        let current = digest(live)?;
        let installed = current == Some(item.next);
        all_new &= installed;
        if saved.is_some() && saved != item.previous || committed && !installed { return Err(ambiguous(work)); }
        if committed || current == item.previous { continue; }
        if current.is_some() && !installed || saved != item.previous { return Err(ambiguous(work)); }
        changes.push((live, current, backup, saved));
    }
    if all_new { return Ok(()); }
    for (live, current, backup, saved) in changes.into_iter().rev() {
        if digest(live)? != current || digest(&backup)? != saved { return Err(ambiguous(work)); }
        if current.is_some() { fs::rename(live, unique(work, ".replaced")?)?; }
        if saved.is_some() { fs::hard_link(backup, live)?; }
    }
    Ok(())
}

pub(super) fn recover(dir: &Path, marker: &Path, targets: &[PathBuf]) -> io::Result<()> {
    if vacant(marker) { return Ok(()); }
    let record = read_record(marker, 64)?;
    let id = std::str::from_utf8(&record).map_err(|_| ambiguous(marker))?;
    if !generated(id, ".update") { return Err(ambiguous(marker)); }
    let work = dir.join(id);
    if !work.symlink_metadata()?.is_dir() || read_record(&work.join("operation"), 64)? != record {
        return Err(ambiguous(marker));
    }
    verify_and_repair(&work, targets)?;
    tracing::warn!("interrupted update files retained at {}", work.display());
    fs::remove_file(marker)
}

pub(super) fn finish(work: &Path, marker: &Path) -> io::Result<()> {
    if read_record(marker, 64)? != name(work)?.as_bytes() { return Err(ambiguous(marker)); }
    fs::remove_file(marker)?;
    for item in ["operation", PUBLISHING, COMPLETE] {
        let path = work.join(item);
        if !vacant(&path) { fs::remove_file(path)?; }
    }
    fs::remove_dir(work)
}
#[cfg(test)]
#[path = "../test/update_journal.rs"]
mod tests;
