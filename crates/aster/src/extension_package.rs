use aster_core::extension_error::ExtensionError as Error;
use aster_core::config::CustomScheme;
use aster_core::update::newer;
use aster_ext::{Manifest, relative_path};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use zip::ZipArchive;

pub const MAX_ARCHIVE: u64 = 64 * 1024 * 1024;
const MAX_EXTRACTED: u64 = 256 * 1024 * 1024;
const MAX_TEXT: u64 = 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const MAX_DEPTH: usize = 64;
const MAX_PREFIX_BYTES: usize = 4 * 1024 * 1024;
const MANIFEST: &str = "extension.toml";
pub const STAGING_PREFIX: &str = ".aster-stage_";
pub const REMOVED_PREFIX: &str = ".aster-stage_removed-";
const REMNANT_PREFIX: &str = ".aster-stage_remnant-";

struct File {
    path: String,
    index: usize,
    size: u64,
    #[cfg(unix)]
    executable_bits: u32,
}

pub struct Package<'a> {
    pub manifest: Manifest,
    archive: ZipArchive<Cursor<&'a [u8]>>,
    files: Vec<File>,
}

impl<'a> Package<'a> {
    pub fn read(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() as u64 > MAX_ARCHIVE { return Err(Error::ArchiveSize); }
        let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(archive_error)?;
        if archive.len() > MAX_ENTRIES { return Err(Error::Entries); }
        let mut entries = HashSet::new();
        let mut paths = HashMap::new();
        let mut files = Vec::new();
        let mut dirs = HashSet::new();
        let mut total = 0u64;
        let mut prefix_bytes = MAX_PREFIX_BYTES;
        for index in 0..archive.len() {
            let entry = archive.by_index(index).map_err(archive_error)?;
            let mut path = entry.name().map_err(archive_error)?.replace('\\', "/");
            let directory = entry.is_dir();
            if directory { path = path.trim_end_matches('/').into(); }
            if path.split('/').count() > MAX_DEPTH { return Err(Error::Entries); }
            relative_path(&path).map_err(|_| Error::Path(path.clone()))?;
            let kind = entry.unix_mode().unwrap_or_default() & 0o170000;
            if !matches!(kind, 0 | 0o100000 | 0o040000) || entry.is_symlink() {
                return Err(Error::UnsupportedEntry(path));
            }
            if !entries.insert(path.clone()) {
                return Err(Error::DuplicateEntry(path));
            }
            for i in path.match_indices('/').map(|(i, _)| i).chain(std::iter::once(path.len())) {
                prefix_bytes = prefix_bytes.checked_sub(i).ok_or(Error::ExpandedSize)?;
                let component = &path[..i];
                if paths.insert(component.to_lowercase(), component.to_owned()).is_some_and(|known| known != component) {
                    return Err(Error::Conflict(path));
                }
                if i < path.len() || directory { dirs.insert(component.to_owned()); }
            }
            if directory { continue; }
            total = total.saturating_add(entry.size());
            if total > MAX_EXTRACTED { return Err(Error::ExpandedSize); }
            files.push(File {
                path, index, size: entry.size(),
                #[cfg(unix)]
                executable_bits: entry.unix_mode().unwrap_or_default() & 0o111,
            });
        }
        if files.iter().any(|file| dirs.contains(&file.path)) {
            return Err(Error::FileDirectory);
        }
        if !files.iter().any(|file| file.path == MANIFEST) {
            let prefix = files.first().and_then(|file| file.path.split_once('/')).map(|(prefix, _)| format!("{prefix}/"))
                .ok_or(Error::ManifestMissing)?;
            for file in &mut files {
                file.path = file.path.strip_prefix(&prefix).ok_or(Error::SingleDirectory)?.into();
            }
        }
        let manifest = Manifest::parse_checked(&Self::read_text(&mut archive, &files, MANIFEST)?).map_err(Error::Manifest)?;
        if let Some(command) = &manifest.command {
            let command = command.replace('\\', "/");
            if !files.iter().any(|file| file.path == command) {
                return Err(Error::Executable(command));
            }
        }
        for scheme in &manifest.schemes {
            let source = Self::read_text(&mut archive, &files, &scheme.file)?;
            let scheme_data: CustomScheme = toml::from_str(&source).map_err(|_| Error::Scheme(scheme.file.clone()))?;
            if scheme_data.name.trim().is_empty() || scheme_data.palette().is_none() {
                return Err(Error::Scheme(scheme.file.clone()));
            }
        }
        Ok(Self { manifest, archive, files })
    }

    fn read_text(archive: &mut ZipArchive<Cursor<&[u8]>>, files: &[File], path: &str) -> Result<String, Error> {
        let normalized = path.replace('\\', "/");
        let file = files.iter().find(|file| file.path == normalized).ok_or_else(|| Error::FileMissing(path.into()))?;
        let mut content = String::new();
        archive.by_index(file.index).map_err(archive_error)?.take(MAX_TEXT + 1).read_to_string(&mut content)?;
        if content.len() as u64 > MAX_TEXT { return Err(Error::FileSize(path.into())); }
        Ok(content)
    }

    pub fn check_version(&self, installed: Option<&str>, expected: Option<(&str, &str)>) -> Result<(), Error> {
        if expected.is_some_and(|(id, version)| self.manifest.id != id || self.manifest.version != version) {
            return Err(Error::Mismatch);
        }
        if installed.is_some_and(|version| !newer(&self.manifest.version, version)) {
            return Err(Error::Installed);
        }
        Ok(())
    }

    pub fn stage(mut self, root: &Path) -> Result<Staging, Error> {
        let stage = Staging::new(root)?;
        for file in self.files {
            let path = stage.0.join(&file.path);
            if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
            let mut output = fs::File::options().create_new(true).write(true).open(&path)?;
            let mut input = self.archive.by_index(file.index).map_err(archive_error)?.take(file.size + 1);
            if io::copy(&mut input, &mut output)? != file.size {
                return Err(Error::EntrySize(file.path));
            }
            #[cfg(unix)]
            if file.executable_bits != 0 {
                use std::os::unix::fs::PermissionsExt;
                output.set_permissions(fs::Permissions::from_mode(0o644 | file.executable_bits))?;
            }
        }
        #[cfg(unix)]
        if let Some(command) = self.manifest.command {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(stage.0.join(command.replace('\\', "/")), fs::Permissions::from_mode(0o755))?;
        }
        Ok(stage)
    }
}

pub struct Staging(PathBuf);

impl Staging {
    fn new(root: &Path) -> Result<Self, Error> {
        Self::create(root, STAGING_PREFIX)
    }

    fn create(root: &Path, prefix: &str) -> Result<Self, Error> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        fs::create_dir_all(root)?;
        loop {
            let path = root.join(format!("{prefix}{}-{}", std::process::id(), SEQUENCE.fetch_add(1, Ordering::Relaxed)));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }

    pub fn place(self, root: &Path, destination: &Path, updating: bool) -> Result<(), Error> {
        if !updating {
            let remnant = set_aside_remnant(root, destination)?;
            if destination.symlink_metadata().is_ok() { return Err(Error::Exists); }
            return crate::extensions::recovery::place(&self.0, destination).map_err(|error| {
                if let Some(remnant) = remnant { let _ = crate::extensions::recovery::place(&remnant, destination); }
                Error::Io(error)
            });
        }
        let backup = Self::create(root, crate::extensions::recovery::PREFIX)?;
        crate::extensions::recovery::record(root, &backup.0, destination, &self.0)?;
        let original = backup.0.join("original");
        fs::rename(destination, &original)?;
        if let Err(error) = crate::extensions::recovery::place(&self.0, destination) {
            if let Err(rollback) = crate::extensions::recovery::place(&original, destination) {
                let path = backup.0.display().to_string();
                std::mem::forget(backup);
                return Err(Error::Restore(path,format!("{error}, {rollback}")));
            }
            return Err(error.into());
        }
        Ok(())
    }
}

pub fn discard(root: &Path, directory: &Path) -> Result<(), Error> {
    let removed = Staging::create(root, REMOVED_PREFIX)?;
    fs::rename(directory, removed.0.join("original")).map_err(Error::Io)
}

fn set_aside_remnant(root: &Path, destination: &Path) -> Result<Option<PathBuf>, Error> {
    let missing = |path: &Path| path.symlink_metadata().is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
    if !destination.symlink_metadata().is_ok_and(|kind| kind.is_dir()) || !missing(&destination.join(MANIFEST)) { return Ok(None); }
    let kept = std::mem::ManuallyDrop::new(Staging::create(root, REMNANT_PREFIX)?);
    let original = kept.0.join("original");
    if let Err(error) = fs::rename(destination, &original) {
        let _ = fs::remove_dir(&kept.0);
        return Err(error.into());
    }
    tracing::warn!("moved an incomplete extension folder to {}", original.display());
    Ok(Some(original))
}

impl Drop for Staging {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!("{}: {error}", self.0.display());
            }
        }
    }
}

fn archive_error(error: zip::result::ZipError) -> Error {
    Error::Archive(error.to_string())
}

#[cfg(test)]
#[path = "../test/extension_package.rs"]
mod tests;
