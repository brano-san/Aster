use aster_core::config::Config;
use aster_core::config_notice::ConfigStatus;
use aster_core::settings::VaultIssue;
use aster_vault::config::{is_encrypted, ConfigCipher};
use aster_vault::{Vault, VaultError};
use std::fs;
use std::io::{self, Write};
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
    saving_raw: bool,
    read: ConfigStatus,
    error: Option<String>,
    batch: Option<SettingsBatch>,
    pub unsent: Option<Box<Config>>,
    retry: Retry,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Retry {
    #[default]
    Ready,
    At(std::time::Instant),
    Started,
    Spent,
}

#[derive(Clone, Default)]
pub struct SettingsBatch {
    failed: std::sync::Arc<std::sync::Mutex<Option<Box<Config>>>>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl SettingsBatch {
    pub fn save(&self, access: &std::sync::Mutex<ConfigAccess>, path: &Path, config: &mut Config, sealed: &str, base: Config) -> io::Result<()> {
        let unwritten = self.failed.lock().unwrap().clone();
        let cancelled = self.cancelled.clone();
        let result = crate::command_output::within(std::time::Duration::from_secs(60), move || cancelled.load(std::sync::atomic::Ordering::Acquire), || {
            with_access(access, |guard| guard.save_settings(path, config, sealed, Some(unwritten.as_deref().unwrap_or(&base))))
        });
        *self.failed.lock().unwrap() = if result.is_ok() { None } else { Some(unwritten.unwrap_or_else(|| Box::new(base))) };
        result
    }
}

pub fn keep_refused_edits(base: &Config, edited: &Config, raw: &Config) -> Result<Config, String> {
    let (mut edited, mut raw) = (edited.clone(), raw.clone());
    crate::settings_merge::align(base, &mut edited, &mut raw);
    let merged = aster_core::sync::rebase_settings(base, &edited, &raw)?;
    aster_core::sync::rebase_settings(base, &raw, &merged)
}

const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(3);

pub fn worth_retrying(error: &io::Error) -> bool {
    !matches!(error.kind(), io::ErrorKind::AlreadyExists | io::ErrorKind::InvalidData)
}

impl SettingsWrites {
    pub fn begin(&mut self) -> SettingsBatch {
        self.revision += 1;
        self.read_revision += 1;
        self.retry = if self.retry == Retry::Started { Retry::Spent } else { Retry::Ready };
        self.batch.get_or_insert_with(Default::default).clone()
    }

    pub fn begin_raw(&mut self) {
        self.read_revision += 1;
        self.saving_raw = true;
    }

    pub fn saving_raw(&self) -> bool { self.saving_raw }

    pub fn accepts_read(&self, revision: u64) -> bool { self.read_revision == revision && !self.saving_raw }

    pub fn finish_raw(&mut self, saved: bool) -> Option<Box<Config>> {
        self.read_revision += 1;
        self.saving_raw = false;
        if !saved { return None; }
        let refused = self.error.as_ref().and_then(|_| self.batch.as_ref()?.failed.lock().unwrap().take().or_else(|| self.unsent.take()));
        self.reset();
        self.read = ConfigStatus::Valid;
        refused
    }

    pub fn discard(&mut self) {
        if let Some(batch) = &self.batch { batch.cancelled.store(true, std::sync::atomic::Ordering::Release); }
        self.reset();
    }

    fn reset(&mut self) {
        self.revision += 1;
        self.read_revision += 1;
        self.batch = None;
        self.unsent = None;
        self.error = None;
        self.retry = Retry::Ready;
    }

    pub fn schedule_retry(&mut self, now: std::time::Instant) {
        if self.retry == Retry::Ready { self.retry = Retry::At(now + RETRY_DELAY); }
    }

    pub fn retry_at(&self) -> Option<std::time::Instant> {
        if let Retry::At(at) = self.retry { Some(at) } else { None }
    }

    pub fn retry_due(&mut self, now: std::time::Instant) -> bool {
        let due = self.retry_at().is_some_and(|at| now >= at);
        if due { self.retry = Retry::Started; }
        due
    }

    pub fn repeating(&self) -> bool { self.retry == Retry::Spent }

    pub fn pending(&self) -> bool { self.batch.is_some() }

    pub fn commit(&mut self, revision: u64, error: Option<String>) -> bool {
        if self.revision != revision { return false; }
        if error.is_none() { self.batch = None; }
        self.error = error;
        true
    }

    pub fn read(&mut self, status: ConfigStatus) -> bool {
        let writable = |status: &ConfigStatus| !matches!(status, ConfigStatus::Unreadable(_));
        let repaired = self.error.is_some() && !writable(&self.read) && writable(&status);
        self.read = status;
        repaired
    }

    pub fn status(&self) -> ConfigStatus {
        if self.pending() && self.error.is_none() { return ConfigStatus::Saving; }
        self.error.clone().map_or_else(|| self.read.clone(), ConfigStatus::Unsaved)
    }
}

thread_local! {
    static LOCK_DEADLINE: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

pub fn limit_lock_wait(deadline: Option<std::time::Instant>) {
    LOCK_DEADLINE.set(deadline);
}

#[cfg(test)]
thread_local! {
    pub(crate) static CLOCK: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

pub fn now() -> std::time::Instant {
    #[cfg(test)]
    if let Some(now) = CLOCK.get() { return now; }
    std::time::Instant::now()
}

fn pause(left: std::time::Duration) {
    let step = left.min(std::time::Duration::from_millis(10));
    #[cfg(test)]
    if let Some(now) = CLOCK.get() {
        CLOCK.set(Some(now + step));
        return;
    }
    std::thread::sleep(step);
}

fn deadline() -> std::time::Instant {
    let limit = now() + std::time::Duration::from_secs(1);
    LOCK_DEADLINE.get().map_or(limit, |expiry| expiry.min(limit))
}

fn wait<T>(until: std::time::Instant, mut probe: impl FnMut() -> io::Result<Option<T>>) -> io::Result<T> {
    loop {
        crate::command_output::check()?;
        let left = until.saturating_duration_since(now());
        if left.is_zero() { return Err(io::ErrorKind::TimedOut.into()); }
        if let Some(lock) = probe()? {
            if now() >= until { return Err(io::ErrorKind::TimedOut.into()); }
            return Ok(lock);
        }
        pause(left);
    }
}

pub fn with_access<T>(access: &std::sync::Mutex<ConfigAccess>, run: impl FnOnce(&mut ConfigAccess) -> io::Result<T>) -> io::Result<T> {
    let until = deadline();
    let mut guard = wait(until, || match access.try_lock() {
        Ok(lock) => Ok(Some(lock)),
        Err(std::sync::TryLockError::WouldBlock) => Ok(None),
        Err(std::sync::TryLockError::Poisoned(_)) => Err(io::Error::other("config access")),
    })?;
    let previous = LOCK_DEADLINE.replace(Some(until));
    let result = run(&mut guard);
    LOCK_DEADLINE.set(previous);
    result
}

fn lock_config(path: &Path) -> io::Result<fs::File> {
    let deadline = deadline();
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
    wait(deadline, || try_lock(&path))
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
                    write_config(path, &config, None, None, None)?;
                    Ok((config.to_text(), true))
                }
                result => result.map(|text| (text, false)),
            }
        }
        result => result.map(|text| (text, false)),
    }
}

fn include_paths(path: &Path, text: &str) -> Result<Vec<(String, PathBuf)>, String> {
    const MAX_COUNT: usize = 256;
    let names = aster_core::config::include_names(text);
    if names.len() > MAX_COUNT { return Err(format!("include: {} > {MAX_COUNT}", names.len())); }
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    Ok(names.into_iter().map(|name| {
        let file = Path::new(&name);
        let full = if file.is_absolute() { file.to_path_buf() } else { dir.join(file) };
        (name, full)
    }).collect())
}

pub fn watched_includes(path: &Path, text: &str) -> Vec<PathBuf> {
    let mut files: Vec<_> = include_paths(path, text).unwrap_or_default().into_iter()
        .filter_map(|(_, file)| (file != path).then_some(file)).collect();
    files.sort_unstable();
    files.dedup();
    files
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
    let paths = include_paths(path, text)?;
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
    Some(watched_includes(path, &text).into_iter().filter_map(|full| fs::metadata(full).and_then(|metadata| metadata.modified()).ok()).fold(main, std::cmp::max))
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

    pub fn read_failure(&self, error: &io::Error) -> ConfigStatus {
        if error.kind() == io::ErrorKind::NotFound && self.cipher.is_none() && !self.skipped { ConfigStatus::Missing }
        else { ConfigStatus::Unreadable(aster_core::i18n::io_error(error)) }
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
        crate::command_output::check()?;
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
        write_config(path, config, self.cipher.as_ref(), existing.as_deref(), existing.as_deref().map(|disk| self.plain_text(disk)).transpose()?.as_deref())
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
            write_config(path, &config, None, Some(&disk), Some(&text))?;
            self.cipher = None;
        } else {
            let updated = Config::replace_vault_seal(&text, sealed)
                .ok_or_else(|| invalid_data("could not update the vault configuration".into()))?;
            let next = rekey.filter(|_| self.cipher.is_some()).map(ConfigCipher::try_new).transpose().map_err(save_error)?;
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
            let cipher = enabled.then(|| ConfigCipher::try_new(passphrase)).transpose().map_err(|_| VaultIssue::SaveFailed)?;
            config.vault.encrypt_config = enabled;
            write_config(path, &config, cipher.as_ref(), Some(&disk), self.plain_text(&disk).ok().as_deref()).map_err(|_| VaultIssue::SaveFailed)?;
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

    pub fn load_sync(&self, path: &Path) -> io::Result<(String, Config)> {
        self.writable()?;
        let _lock = lock_config(path)?;
        let (text, config) = self.load_document(path)?;
        let config = config.map_err(invalid_data)?;
        ensure_writable(&config)?;
        Ok((text, config))
    }

    pub fn save_sync(&mut self, path: &Path, expected: &str, text: &str) -> io::Result<()> {
        self.writable()?;
        ensure_writable(&self.parse_document(path, text).map_err(invalid_data)?)?;
        let _lock = lock_config(path)?;
        crate::command_output::check()?;
        let disk = fs::read_to_string(path)?;
        let current = self.plain_text(&disk)?;
        expect_source(Some(&current), Some(expected))?;
        ensure_writable(&self.parse_document(path, &current).map_err(invalid_data)?)?;
        if current != text {
            write_document(path, &commented(Some(&current), text.to_owned()), self.cipher.as_ref(), Some(Some(&disk)))?;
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

fn write_config(path: &Path, config: &Config, cipher: Option<&ConfigCipher>, expected: Option<&str>, source: Option<&str>) -> io::Result<()> {
    ensure_writable(config)?;
    let text = commented(source, config.to_text());
    if text.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "could not serialize configuration"));
    }
    write_document(path, &text, cipher, Some(expected))
}

fn commented(source: Option<&str>, text: String) -> String {
    source.and_then(|source| aster_core::config_text::keep_comments(source, &text)).unwrap_or(text)
}

fn save_error<E>(_: E) -> io::Error { io::Error::other(VaultIssue::SaveFailed.message()) }

fn write_document(path: &Path, text: &str, cipher: Option<&ConfigCipher>, expected: Option<Option<&str>>) -> io::Result<()> {
    match cipher {
        Some(cipher) => write_text(path, &cipher.try_encrypt(text).map_err(save_error)?, expected),
        None => write_text(path, text, expected),
    }
}

pub(crate) fn write_text(path: &Path, text: &str, expected: Option<Option<&str>>) -> io::Result<()> {
    write_with(path, expected, |file| file.write_all(text.as_bytes()))
}

pub(crate) fn write_with(path: &Path, expected: Option<Option<&str>>, write: impl FnOnce(&mut fs::File) -> io::Result<()>) -> io::Result<()> {
    let target = match path.canonicalize() {
        Ok(target) => target,
        Err(e) if e.kind() == io::ErrorKind::NotFound => path.to_owned(),
        Err(e) => return Err(e),
    };
    let permissions = fs::metadata(&target).ok().map(|m| m.permissions());
    if permissions.as_ref().is_some_and(fs::Permissions::readonly) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "configuration is read-only"));
    }
    install_document(&target, write, permissions.as_ref(), expected, |temp, target| {
        #[cfg(windows)]
        if permissions.is_some() {
            return aster_platform_windows::replace_file(target, temp);
        }
        fs::rename(temp, target)
    })
}

fn install_document(target: &Path, write: impl FnOnce(&mut fs::File) -> io::Result<()>, permissions: Option<&fs::Permissions>, expected: Option<Option<&str>>, mut install: impl FnMut(&Path, &Path) -> io::Result<()>) -> io::Result<()> {
    aster_platform::atomic_file::replace_with::<crate::Native>(target, permissions, write, |temp| {
        for attempt in 0..=2 {
            if let Some(expected) = expected {
                expect_source(source(target)?.as_deref(), expected)?;
            }
            crate::command_output::check()?;
            match install(temp, target) {
                Err(error) if attempt < 2 && matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::AlreadyExists)
                    && temp.try_exists()? => std::thread::sleep(std::time::Duration::from_millis(10)),
                result => return result,
            }
        }
        unreachable!()
    })
}

#[cfg(test)]
#[path = "../test/config_file.rs"]
mod tests;
