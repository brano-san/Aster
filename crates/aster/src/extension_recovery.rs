use super::{direct_subdirectory, read_text, Error, ScanError, MANIFEST, STAGING_PREFIX};
use aster_ext::Manifest;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub(crate) const PREFIX: &str = ".aster-stage_replace-";
const RECORD: &str = "replace-v1.json";

pub(super) fn lock(root: &Path) -> io::Result<fs::File> {
    #[cfg(windows)]
    use aster_platform_windows::config_lock;
    #[cfg(target_os = "linux")]
    use aster_platform_linux::config_lock;
    fs::create_dir_all(root)?;
    config_lock::lock(&root.join(".aster-extensions.lock"))
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    destination: String,
    pending: String,
    id: String,
    previous: String,
    next: String,
}

fn directory(root: &Path, name: &str) -> Result<PathBuf, Error> {
    if name.contains(['/', '\\']) || aster_ext::relative_path(name).is_err() { return Err(Error::Outside); }
    Ok(root.join(name))
}

fn manifest(root: &Path, path: &Path) -> Result<(Manifest, String), Error> {
    if !path.symlink_metadata()?.is_dir() || !direct_subdirectory(root, path) || !path.join(MANIFEST).symlink_metadata()?.is_file() {
        return Err(Error::Outside);
    }
    let text = read_text(path, MANIFEST)?;
    Ok((Manifest::parse_checked(&text).map_err(Error::Manifest)?, text))
}

pub(crate) fn record(root: &Path, backup: &Path, destination: &Path, pending: &Path) -> Result<(), Error> {
    let name = |path: &Path| path.file_name().and_then(|n| n.to_str()).map(str::to_owned).ok_or(Error::Outside);
    let (old, _) = manifest(root, destination)?;
    let (new, _) = manifest(root, pending)?;
    if old.id != new.id || !aster_core::update::newer(&new.version, &old.version) { return Err(Error::Changed); }
    let plan = Plan { destination: name(destination)?, pending: name(pending)?, id: old.id, previous: old.version, next: new.version };
    directory(root, &plan.destination)?;
    let mut file = fs::File::create_new(backup.join(RECORD))?;
    file.write_all(&serde_json::to_vec(&plan).map_err(io::Error::other)?)?;
    file.sync_all()?;
    Ok(())
}

pub(crate) fn place(source: &Path, destination: &Path) -> io::Result<()> {
    match destination.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::rename(source, destination),
        Err(error) => Err(error),
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
    }
}

fn verify(root: &Path, backup: &Path) -> Result<(Plan, PathBuf, String), Error> {
    if !direct_subdirectory(root, backup) || !backup.join(RECORD).symlink_metadata()?.is_file() { return Err(Error::Outside); }
    let plan: Plan = serde_json::from_str(&read_text(backup, RECORD)?).map_err(|_| Error::Changed)?;
    let destination = directory(root, &plan.destination)?;
    let pending = directory(root, &plan.pending)?;
    if plan.destination.starts_with(STAGING_PREFIX) || !plan.pending.starts_with(STAGING_PREFIX) || plan.pending.starts_with(PREFIX) {
        return Err(Error::Outside);
    }
    let (old, text) = manifest(backup, &backup.join("original"))?;
    let (new, _) = manifest(root, &pending)?;
    if old.id != plan.id || new.id != plan.id || old.version != plan.previous || new.version != plan.next
        || !aster_core::update::newer(&plan.next, &plan.previous) {
        return Err(Error::Changed);
    }
    Ok((plan, destination, text))
}

pub(super) fn recover(root: &Path, backups: Vec<PathBuf>, sources: &mut Vec<(PathBuf, String)>, errors: &mut Vec<ScanError>) {
    if backups.is_empty() { return; }
    let mut ids = std::collections::HashSet::new();
    for (_, text) in sources.iter() {
        if let Ok(manifest) = Manifest::parse_checked(text) { ids.insert(manifest.id); }
    }
    let mut plans = Vec::new();
    let report = |directory: PathBuf, error: Error| ScanError {
        error: Error::Restore(directory.display().to_string(), error.message()).message(), directory,
    };
    for backup in backups {
        match verify(root, &backup) {
            Ok((plan, destination, text)) => plans.push((backup, plan, destination, text)),
            Err(error) => errors.push(report(backup, error)),
        }
    }
    for (backup, plan, destination, text) in &plans {
        if ids.contains(&plan.id) || plans.iter().any(|(other, candidate, path, _)| other != backup && (plan.id == candidate.id || destination == path)) {
            errors.push(report(backup.clone(), Error::Changed));
            continue;
        }
        if let Err(error) = place(&backup.join("original"), destination) {
            errors.push(report(backup.clone(), Error::Io(error)));
            continue;
        }
        sources.push((destination.clone(), text.clone()));
        if let Err(error) = fs::remove_file(backup.join(RECORD)).and_then(|()| fs::remove_dir(backup)) {
            errors.push(report(backup.clone(), Error::Io(error)));
        }
    }
}

#[cfg(test)]
#[path = "../test/extension_recovery.rs"]
mod tests;
