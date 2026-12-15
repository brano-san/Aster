use aster_core::config::Config;
use aster_core::settings::VaultIssue;
use aster_vault::config::{is_encrypted, ConfigCipher};
use aster_vault::{Vault, VaultError};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct ConfigAccess {
    cipher: Option<ConfigCipher>,
    skipped: bool,
}

#[derive(Default)]
pub struct SettingsWrites {
    pub revision: u64,
    pub read_revision: u64,
    error: Option<String>,
    batch: Option<SettingsBatch>,
}

#[derive(Clone, Default)]
pub struct SettingsBatch(std::sync::Arc<std::sync::Mutex<Option<Box<Config>>>>);

impl SettingsBatch {
    pub fn save(&self, access: &ConfigAccess, path: &Path, config: &mut Config, sealed: &str, base: Config) -> io::Result<()> {
        let mut failed = self.0.lock().unwrap();
        let result = access.save_settings(path, config, sealed, Some(failed.as_deref().unwrap_or(&base)));
        if result.is_ok() { *failed = None; }
        else if failed.is_none() { *failed = Some(Box::new(base)); }
        result
    }
}

impl SettingsWrites {
    pub fn begin(&mut self) -> SettingsBatch {
        self.revision += 1;
        self.read_revision += 1;
        self.batch.get_or_insert_with(Default::default).clone()
    }

    pub fn begin_raw(&mut self) { self.read_revision += 1; }

    pub fn finish_raw(&mut self, saved: bool) {
        self.read_revision += 1;
        if saved {
            self.revision += 1;
            self.batch = None;
            self.error = None;
        }
    }

    pub fn pending(&self) -> bool { self.batch.is_some() }

    pub fn commit(&mut self, revision: u64, error: Option<String>) -> bool {
        if self.revision != revision { return false; }
        if error.is_none() { self.batch = None; }
        self.error = error;
        true
    }

    pub fn status(&self, read_error: Option<String>) -> Option<String> {
        self.error.clone().or(read_error)
    }
}

thread_local! {
    static LOCK_DEADLINE: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

pub fn limit_lock_wait(deadline: Option<std::time::Instant>) {
    LOCK_DEADLINE.set(deadline);
}

fn lock_config(path: &Path) -> io::Result<fs::File> {
    use std::time::{Duration, Instant};
    let limit = Instant::now() + Duration::from_secs(1);
    let deadline = LOCK_DEADLINE.get().map_or(limit, |expiry| expiry.min(limit));
    let target = match path.canonicalize() {
        Ok(target) => target,
        Err(error) if error.kind() == io::ErrorKind::NotFound => path.to_owned(),
        Err(error) => return Err(error),
    };
    let path = target.with_extension("toml.lock");
    #[cfg(windows)]
    use aster_platform_windows::config_lock::try_lock;
    #[cfg(target_os = "linux")]
    use aster_platform_linux::config_lock::try_lock;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() { return Err(io::ErrorKind::TimedOut.into()); }
        if let Some(lock) = try_lock(&path)? { return Ok(lock); }
        std::thread::sleep(left.min(Duration::from_millis(10)));
    }
}

pub fn read_initial(path: &Path) -> io::Result<(String, bool)> {
    match fs::read_to_string(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)?;
            }
            let _lock = lock_config(path)?;
            match fs::read_to_string(path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let config = Config::default();
                    write_config(path, &config, None, None)?;
                    Ok((config.to_text(), true))
                }
                result => result.map(|text| (text, false)),
            }
        }
        result => result.map(|text| (text, false)),
    }
}

pub fn include_paths(path: &Path, text: &str) -> Vec<(String, std::path::PathBuf)> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    aster_core::config::include_names(text).into_iter().map(|name| {
        let file = Path::new(&name);
        let full = if file.is_absolute() { file.to_path_buf() } else { dir.join(file) };
        (name, full)
    }).collect()
}

pub fn read_includes(path: &Path, text: &str) -> Result<Vec<aster_core::config::IncludedFile>, String> {
    use std::io::Read;
    load_includes(path, text, |file, limit| {
        let mut source = String::new();
        fs::File::open(file)?.take(limit as u64).read_to_string(&mut source)?;
        Ok(source)
    })
}

fn load_includes(path: &Path, text: &str, mut read: impl FnMut(&Path, usize) -> io::Result<String>) -> Result<Vec<aster_core::config::IncludedFile>, String> {
    const MAX_COUNT: usize = 256;
    let paths = include_paths(path, text);
    if paths.len() > MAX_COUNT { return Err(format!("include: {} > {MAX_COUNT}", paths.len())); }
    let mut remaining: usize = 16 << 20;
    let mut cache = std::collections::HashMap::<PathBuf, (usize, usize)>::new();
    let mut files = Vec::<aster_core::config::IncludedFile>::with_capacity(paths.len());
    for (name, full) in paths {
        let over = || format!("include · {name}: {}", aster_core::i18n::tf("File exceeds {limit} MiB", &[("limit", "16")]));
        if let Some(&(index, size)) = cache.get(&full) {
            remaining = remaining.checked_sub(size).ok_or_else(over)?;
            let mut file = files[index].clone();
            file.name = name;
            files.push(file);
        } else {
            let source = read(&full, remaining + 1).map_err(|error| format!("{name}: {error}"))?;
            remaining = remaining.checked_sub(source.len()).ok_or_else(over)?;
            cache.insert(full, (files.len(), source.len()));
            files.push(aster_core::config::IncludedFile::parse(&name, &source)?);
        }
    }
    Ok(files)
}

pub fn parse_at(path: &Path, text: &str) -> Result<Config, String> {
    Config::parse_with(text, read_includes(path, text)?)
}

pub fn config_stamp(path: &Path) -> Option<std::time::SystemTime> {
    let main = fs::metadata(path).and_then(|metadata| metadata.modified()).ok()?;
    let text = fs::read_to_string(path).ok().filter(|text| !is_encrypted(text)).unwrap_or_default();
    Some(include_paths(path, &text).into_iter().filter_map(|(_, full)| fs::metadata(full).and_then(|metadata| metadata.modified()).ok()).fold(main, std::cmp::max))
}

fn parse(path: &Path, text: &str) -> io::Result<Config> {
    parse_at(path, text).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub fn vault_issue(error: VaultError) -> VaultIssue {
    match error {
        VaultError::WrongPassphrase => VaultIssue::WrongPassphrase,
        VaultError::Corrupted(_) => VaultIssue::Corrupted,
        VaultError::Unsupported(_) => VaultIssue::Unsupported,
    }
}

impl ConfigAccess {
    fn plain_text<'a>(&self, text: &'a str) -> io::Result<std::borrow::Cow<'a, str>> {
        if is_encrypted(text) {
            let cipher = self.cipher.as_ref().ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "config is encrypted"))?;
            cipher.decrypt(text).map(std::borrow::Cow::Owned).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "could not decrypt config"))
        } else if self.cipher.is_some() {
            Err(io::Error::new(io::ErrorKind::InvalidData, "config encryption changed on disk"))
        } else {
            Ok(std::borrow::Cow::Borrowed(text))
        }
    }

    fn parse_document(&self, path: &Path, text: &str) -> Result<Config, String> {
        let mut config = parse_at(path, text)?;
        config.vault.encrypt_config = self.cipher.is_some();
        Ok(config)
    }

    pub fn load_document(&self, path: &Path) -> io::Result<(String, Result<Config, String>)> {
        let disk = fs::read_to_string(path)?;
        let text = self.plain_text(&disk)?.into_owned();
        let config = self.parse_document(path, &text);
        Ok((text, config))
    }

    pub fn load(&self, path: &Path) -> io::Result<Config> {
        self.load_document(path)?.1.map_err(invalid_data)
    }

    pub fn unlock(&mut self, path: &Path, passphrase: &str) -> Result<Config, VaultIssue> {
        if self.skipped {
            return Err(VaultIssue::Locked);
        }
        let text = fs::read_to_string(path).map_err(|_| VaultIssue::ConfigReadFailed)?;
        let (clear, cipher) = ConfigCipher::open(&text, passphrase).map_err(vault_issue)?;
        let mut config = parse(path, &clear).map_err(|_| VaultIssue::ConfigReadFailed)?;
        config.vault.encrypt_config = true;
        self.cipher = Some(cipher);
        Ok(config)
    }

    pub fn skip(&mut self) {
        self.cipher = None;
        self.skipped = true;
    }

    fn writable(&self) -> io::Result<()> {
        if self.skipped {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "encrypted config was skipped"))
        } else {
            Ok(())
        }
    }

    pub fn save_settings(&self, path: &Path, config: &mut Config, sealed: &str, base: Option<&Config>) -> io::Result<()> {
        self.writable()?;
        let _lock = lock_config(path)?;
        let existing = source(path)?;
        config.vault.sealed = match &existing {
            Some(disk) => {
                let mut disk = self.read_writable(path, disk)?;
                if let Some(base) = base.filter(|base| *base != &disk) {
                    crate::settings_merge::align(base, config, &mut disk);
                    let merged = aster_core::sync::rebase_settings(base, config, &disk).map_err(invalid_data)?;
                    let preserved = aster_core::sync::rebase_settings(base, &disk, &merged).map_err(invalid_data)?;
                    if preserved != merged {
                        return Err(io::Error::new(io::ErrorKind::AlreadyExists, aster_core::i18n::t("The config file changed on disk").to_owned()));
                    }
                    *config = merged;
                }
                disk.vault.sealed
            }
            None if self.cipher.is_none() => sealed.to_owned(),
            None => return Err(io::Error::new(io::ErrorKind::NotFound, "encrypted configuration is missing")),
        };
        config.vault.encrypt_config = self.cipher.is_some();
        write_config(path, config, self.cipher.as_ref(), existing.as_deref())
    }

    pub fn save_vault(&mut self, path: &Path, expected: &str, sealed: &str, rekey: Option<&str>) -> io::Result<bool> {
        self.writable()?;
        let _lock = lock_config(path)?;
        let disk = fs::read_to_string(path)?;
        let text = self.plain_text(&disk)?;
        let mut config = self.parse_document(path, &text).map_err(invalid_data)?;
        ensure_writable(&config)?;
        if config.vault.sealed != expected {
            return Err(io::Error::other("vault changed on disk"));
        }
        if self.cipher.is_some() && sealed.is_empty() {
            config.vault.sealed.clear();
            config.vault.encrypt_config = false;
            write_config(path, &config, None, Some(&disk))?;
            self.cipher = None;
        } else {
            let updated = Config::replace_vault_seal(&text, sealed)
                .ok_or_else(|| invalid_data("could not update the vault configuration".into()))?;
            let next = rekey.filter(|_| self.cipher.is_some()).map(ConfigCipher::new);
            write_document(path, &updated, next.as_ref().or(self.cipher.as_ref()), Some(Some(&disk)))?;
            if next.is_some() {
                self.cipher = next;
            }
        }
        Ok(self.cipher.is_some())
    }

    pub fn set_encryption(&mut self, path: &Path, sealed: &str, passphrase: &str, enabled: bool) -> Result<(), VaultIssue> {
        self.writable().map_err(|_| VaultIssue::SaveFailed)?;
        let _lock = lock_config(path).map_err(|_| VaultIssue::SaveFailed)?;
        let disk = fs::read_to_string(path).map_err(|_| VaultIssue::ConfigReadFailed)?;
        let mut config = self.read_writable(path, &disk).map_err(|_| VaultIssue::ConfigReadFailed)?;
        if sealed.is_empty() || config.vault.sealed != sealed {
            return Err(VaultIssue::NotConfigured);
        }
        Vault::open(sealed, passphrase).map_err(vault_issue)?;
        if config.vault.encrypt_config != enabled {
            let cipher = enabled.then(|| ConfigCipher::new(passphrase));
            config.vault.encrypt_config = enabled;
            write_config(path, &config, cipher.as_ref(), Some(&disk)).map_err(|_| VaultIssue::SaveFailed)?;
            self.cipher = cipher;
        }
        Ok(())
    }
}

fn invalid_data(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn ensure_writable(config: &Config) -> io::Result<()> {
    if config.read_only() {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, config.read_only_message()))
    } else {
        Ok(())
    }
}

impl ConfigAccess {
    fn read_writable(&self, path: &Path, disk: &str) -> io::Result<Config> {
        let config = self.parse_document(path, &self.plain_text(disk)?).map_err(invalid_data)?;
        ensure_writable(&config)?;
        Ok(config)
    }

    pub fn load_sync(&self, path: &Path) -> io::Result<(String, Config, std::time::SystemTime)> {
        self.writable()?;
        let _lock = lock_config(path)?;
        let (text, config) = self.load_document(path)?;
        let config = config.map_err(invalid_data)?;
        ensure_writable(&config)?;
        Ok((text, config, fs::metadata(path)?.modified()?))
    }

    pub fn save_sync(&mut self, path: &Path, expected: &str, text: &str) -> io::Result<()> {
        self.writable()?;
        ensure_writable(&self.parse_document(path, text).map_err(invalid_data)?)?;
        let _lock = lock_config(path)?;
        let disk = fs::read_to_string(path)?;
        let current = self.plain_text(&disk)?;
        expect_source(Some(&current), Some(expected))?;
        ensure_writable(&self.parse_document(path, &current).map_err(invalid_data)?)?;
        if current != text {
            write_document(path, text, self.cipher.as_ref(), Some(Some(&disk)))?;
        }
        Ok(())
    }

    pub fn save_raw(&self, path: &Path, expected: Option<&str>, text: &str) -> io::Result<Config> {
        self.writable()?;
        let config = self.parse_document(path, text).map_err(invalid_data)?;
        ensure_writable(&config)?;
        let _lock = lock_config(path)?;
        let disk = source(path)?;
        if disk.is_none() && self.cipher.is_some() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "encrypted configuration is missing"));
        }
        let existing = disk.as_deref().map(|disk| self.plain_text(disk)).transpose()?;
        if let Some(old) = existing.as_deref().and_then(|source| self.parse_document(path, source).ok()) {
            ensure_writable(&old)?;
            if self.cipher.is_some() && old.vault.sealed != config.vault.sealed {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, VaultIssue::SaveFailed.message()));
            }
        }
        expect_source(existing.as_deref(), expected)?;
        write_document(path, text, self.cipher.as_ref(), Some(disk.as_deref()))?;
        Ok(config)
    }
}

fn source(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn expect_source(existing: Option<&str>, expected: Option<&str>) -> io::Result<()> {
    if existing != expected {
        Err(io::Error::new(io::ErrorKind::AlreadyExists, "configuration changed on disk"))
    } else {
        Ok(())
    }
}

pub fn write_defaults(dir: &Path) -> io::Result<PathBuf> {
    let path = dir.join("defaults.toml");
    if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "defaults.toml is a symbolic link"));
    }
    write_text(&path, &Config::defaults_text(), None)?;
    Ok(path)
}

fn write_config(path: &Path, config: &Config, cipher: Option<&ConfigCipher>, expected: Option<&str>) -> io::Result<()> {
    ensure_writable(config)?;
    let text = config.to_text();
    if text.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "could not serialize configuration"));
    }
    write_document(path, &text, cipher, Some(expected))
}

fn write_document(path: &Path, text: &str, cipher: Option<&ConfigCipher>, expected: Option<Option<&str>>) -> io::Result<()> {
    match cipher {
        Some(cipher) => write_text(path, &cipher.encrypt(text), expected),
        None => write_text(path, text, expected),
    }
}

pub(crate) fn write_text(path: &Path, text: &str, expected: Option<Option<&str>>) -> io::Result<()> {
    let target = match path.canonicalize() {
        Ok(target) => target,
        Err(e) if e.kind() == io::ErrorKind::NotFound => path.to_owned(),
        Err(e) => return Err(e),
    };
    let permissions = fs::metadata(&target).ok().map(|m| m.permissions());
    if permissions.as_ref().is_some_and(fs::Permissions::readonly) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "configuration is read-only"));
    }
    aster_platform::atomic_file::replace::<crate::Native>(&target, text.as_bytes(), permissions.as_ref(), |temp| {
        if let Some(expected) = expected {
            expect_source(source(&target)?.as_deref(), expected)?;
        }
        #[cfg(windows)]
        if permissions.is_some() {
            return aster_platform_windows::replace_file(&target, temp);
        }
        fs::rename(temp, &target)
    })
}

#[cfg(test)]
#[path = "../test/config_file.rs"]
mod tests;
