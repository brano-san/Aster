use aster_core::extensions::{Grant, Status};
use aster_ext::{Manifest, Permissions};
use sha2::{Digest, Sha256};
use std::{fs, io, path::{Path, PathBuf}};

fn path(root: Option<&Path>, grant: &Grant) -> io::Result<PathBuf> {
    let data = root.and_then(Path::parent).ok_or_else(|| io::Error::other("Extension data directory unavailable"))?;
    let key = Sha256::digest(serde_json::to_vec(&(&grant.id, &grant.version))?);
    use std::fmt::Write;
    let mut name = String::new();
    for byte in key { write!(name, "{byte:02x}").unwrap(); }
    name.push_str(".json");
    Ok(data.join("extension-permissions").join(name))
}

pub fn status(root: Option<&Path>, manifest: &Manifest) -> Option<Status> {
    let grant = Grant::from(manifest);
    let record = path(root, &grant).and_then(fs::read);
    match record {
        Ok(bytes) => match serde_json::from_slice::<Option<Permissions>>(&bytes) {
            Ok(Some(allowed)) if grant.permissions.is_subset(&allowed) => None,
            Ok(None) => Some(Status::Revoked),
            Ok(_) => Some(Status::NeedsPermission),
            Err(error) => Some(Status::Failed(error.to_string())),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound && (manifest.permissions.is_none() || grant.permissions.is_empty()) => None,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(Status::NeedsPermission),
        Err(error) => Some(Status::Failed(error.to_string())),
    }
}

pub fn save(root: Option<&Path>, grant: &Grant, allow: bool) -> io::Result<()> {
    use std::io::Write;
    let target = path(root, grant)?;
    fs::create_dir_all(target.parent().unwrap())?;
    let temporary = target.with_extension(format!("{}.tmp", std::process::id()));
    let bytes = serde_json::to_vec(&allow.then_some(&grant.permissions))?;
    let mut file = fs::File::create(&temporary)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temporary, target)
}

#[cfg(test)]
#[path = "../test/extension_grants.rs"]
mod tests;
