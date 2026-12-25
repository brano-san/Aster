use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[path = "update_journal.rs"]
mod journal;

pub struct Installation {
    interrupted: bool,
    owner: File,
    work: PathBuf,
    marker: PathBuf,
}

impl Installation {
    pub fn begin(dir: &Path, targets: &[PathBuf]) -> io::Result<Self> {
        #[cfg(windows)]
        use aster_platform_windows::config_lock;
        #[cfg(target_os = "linux")]
        use aster_platform_linux::config_lock;
        let owner = config_lock::try_lock(&dir.join(".aster-update.lock"))?.ok_or(io::ErrorKind::WouldBlock)?;
        let marker = dir.join(".aster-update");
        journal::recover(dir, &marker, targets)?;
        let work = unique(dir, ".update")?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(false).create(&work)?;
        let operation = work.join("operation");
        let name = work.file_name().unwrap().as_encoded_bytes();
        let result = exclusive(&operation, name).and_then(|file| {
            drop(file);
            fs::hard_link(&operation, &marker)
        });
        if let Err(error) = result {
            let _ = fs::remove_file(operation);
            let _ = fs::remove_dir(work);
            return Err(error);
        }
        Ok(Self { interrupted: false, owner, work, marker })
    }

    pub fn remove_abandoned(&self) -> io::Result<()> {
        journal::remove_abandoned(self.work.parent().unwrap(), std::time::SystemTime::now())
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        if !self.interrupted {
            if let Err(error) = journal::finish(&self.work, &self.marker) {
                tracing::warn!("update files retained at {}: {error}", self.work.display());
            }
        }
        if let Err(error) = self.owner.unlock() { tracing::warn!("update lock not released: {error}"); }
    }
}

fn wait_free<T>(mut begin: impl FnMut() -> io::Result<T>, mut pause: impl FnMut(Duration)) -> io::Result<T> {
    for _ in 0..40 {
        match begin() {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => pause(Duration::from_millis(50)),
            result => return result,
        }
    }
    begin()
}

pub fn unique(dir: &Path, suffix: &str) -> io::Result<PathBuf> {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(dir.join(format!("aster-{:032x}{suffix}", u128::from_le_bytes(nonce))))
}

pub fn exclusive(path: &Path, bytes: &[u8]) -> io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.read(true).write(true).create_new(true).open(path)?;
    if let Err(error) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(file)
}

struct Entry<'a> {
    live: PathBuf,
    staged: PathBuf,
    handle: Option<File>,
    bytes: &'a [u8],
    backup: Option<(PathBuf, PathBuf)>,
    published: bool,
}

impl Drop for Entry<'_> {
    fn drop(&mut self) {
        self.handle.take();
        if let Err(error) = fs::remove_file(&self.staged) {
            tracing::warn!("update cleanup {}: {error}", self.staged.display());
        }
    }
}

fn vacant(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

impl<'a> Entry<'a> {
    fn stage(lock: &Installation, live: PathBuf, bytes: &'a [u8]) -> io::Result<Self> {
        let staged = unique(&lock.work, ".new")?;
        let handle = Some(exclusive(&staged, bytes)?);
        let entry = Self { live, staged, handle, bytes, backup: None, published: false };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            entry.handle.as_ref().unwrap().set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        Ok(entry)
    }

    fn verify(&self, path: &Path) -> io::Result<()> {
        let invalid = || io::Error::other(format!("update file changed: {}", path.display()));
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file() || meta.len() != self.bytes.len() as u64 { return Err(invalid()); }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let source = self.handle.as_ref().unwrap().metadata()?;
            if (source.dev(), source.ino()) != (meta.dev(), meta.ino()) { return Err(invalid()); }
        }
        let mut file = File::open(path)?;
        let mut buffer = [0; 65536];
        for chunk in self.bytes.chunks(buffer.len()) {
            file.read_exact(&mut buffer[..chunk.len()])?;
            if &buffer[..chunk.len()] != chunk { return Err(invalid()); }
        }
        if file.read(&mut buffer[..1])? != 0 { return Err(invalid()); }
        Ok(())
    }

    fn publish(&mut self, lock: &Installation) -> io::Result<()> {
        self.publish_with(lock, |staged, live| fs::hard_link(staged, live))
    }

    fn publish_with(&mut self, lock: &Installation, link: impl FnOnce(&Path, &Path) -> io::Result<()>) -> io::Result<()> {
        self.verify(&self.staged)?;
        if !vacant(&self.live) {
            if !fs::symlink_metadata(&self.live)?.is_file() { return Err(io::Error::other("invalid update destination")); }
            let slots = || (0..=crate::update::OLD_SLOTS).map(|k| crate::update::old_name(&self.live, k));
            let old = match slots().find(|path| vacant(path)) {
                Some(path) => path,
                None if slots().all(|path| path.symlink_metadata().is_ok_and(|meta| meta.is_file())) => unique(&lock.work, ".retained")?,
                None => return Err(io::Error::other("no free backup slot")),
            };
            let saved = self.staged.with_extension("backup");
            if !vacant(&saved) { return Err(io::ErrorKind::AlreadyExists.into()); }
            fs::rename(&self.live, &saved)?;
            self.backup = Some((saved, old));
        }
        link(&self.staged, &self.live)?;
        self.published = true;
        self.verify(&self.live)
    }

    fn rollback(&mut self) -> io::Result<()> {
        if self.published {
            self.verify(&self.live)?;
            self.handle.take();
            fs::remove_file(&self.live)?;
        }
        if let Some((saved, _)) = &self.backup {
            if !vacant(&self.live) { return Err(io::ErrorKind::AlreadyExists.into()); }
            fs::rename(saved, &self.live)?;
        }
        Ok(())
    }
}

pub fn swap(dir: &Path, files: &[(String, Vec<u8>)]) -> Result<(), String> {
    swap_with(dir, files, |saved, old| fs::rename(saved, old))
}

fn swap_with(dir: &Path, files: &[(String, Vec<u8>)], retain: impl Fn(&Path, &Path) -> io::Result<()>) -> Result<(), String> {
    if files.iter().any(|(name, _)| Path::new(name).file_name() != Some(name.as_ref())) { return Err("invalid installation name".into()); }
    let targets: Vec<_> = files.iter().map(|(name, _)| dir.join(name)).collect();
    let mut lock = wait_free(|| Installation::begin(dir, &targets), std::thread::sleep).map_err(|error| format!("{}: {error}", dir.join(".aster-update").display()))?;
    let mut staged = Vec::new();
    for (name, bytes) in files {
        staged.push(Entry::stage(&lock, dir.join(name), bytes).map_err(|e| format!("{name}: {e}"))?);
    }
    journal::prepare(&lock.work, &staged).map_err(|error| error.to_string())?;
    for i in 0..staged.len() {
        if let Err(error) = staged[i].publish(&lock) {
            let mut reason = format!("{}: {error}", staged[i].live.display());
            for entry in staged[..=i].iter_mut().rev() {
                if let Err(error) = entry.rollback() {
                    lock.interrupted = true;
                    reason.push_str(&format!("; rollback {}: {error}", entry.live.display()));
                    if let Some((saved, _)) = &entry.backup {
                        reason.push_str(&format!("; backup: {}", saved.display()));
                    }
                }
            }
            return Err(reason);
        }
    }
    if let Err(error) = journal::complete(&lock.work) {
        tracing::warn!("update backups retained at {}: {error}", lock.work.display());
        return Ok(());
    }
    for entry in &staged {
        if let Some((saved, old)) = &entry.backup {
            if !vacant(old) || retain(saved, old).is_err() {
                tracing::warn!("update backup retained: {}", saved.display());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../test/update_files.rs"]
mod tests;
