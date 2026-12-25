#[path = "key_import.rs"]
mod key_import;

use key_import::{Import, Reader};
use aster_core::settings::{VaultEntry, VaultIssue, VaultView};
use aster_core::vault_settings::{VaultAction, VaultReply};
use aster_ssh::secrets::{key_file_key, private_key_id, Secrets as SecretStore};
use aster_vault::{kind_for_key, SecretKind, Vault};
use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub trait SystemStore: SecretStore {
    fn get_while(&self, key: &str, active: &dyn Fn() -> bool) -> Option<String>;
    fn try_delete(&self, key: &str) -> bool;
}

impl<P: aster_platform::Platform> SystemStore for System<P> {
    fn get_while(&self, key: &str, active: &dyn Fn() -> bool) -> Option<String> { P::secret_get_while(key, active) }

    fn try_delete(&self, key: &str) -> bool {
        P::try_secret_delete(key)
    }
}

pub struct System<P>(std::marker::PhantomData<fn() -> P>);

impl<P> Default for System<P> {
    fn default() -> Self {
        Self(std::marker::PhantomData)
    }
}

impl<P: aster_platform::Platform> SecretStore for System<P> {
    fn get(&self, key: &str) -> Option<String> {
        P::secret_get(key)
    }

    fn set(&self, key: &str, value: &str) -> bool {
        P::secret_set(key, value)
    }

    fn delete(&self, key: &str) {
        P::secret_delete(key);
    }
}

pub enum VaultCommand {
    Create(Sensitive),
    Unlock(Sensitive),
    Lock,
    Change { old: Sensitive, new: Sensitive },
    Erase(Option<Sensitive>),
}

pub struct VaultUpdate {
    pub view: VaultView,
    pub sealed: Option<String>,
}

pub type Reply<T> = Box<dyn FnOnce(T) + Send>;
type ResolveKey = Box<dyn FnOnce() -> std::io::Result<Option<String>> + Send>;
type SaveSettings = Box<dyn FnOnce(&str, aster_core::config::Config) -> Option<(String, u32)> + Send>;
type SettingsSlot = std::sync::Mutex<Option<SaveSettings>>;
type SyncConfig = Box<dyn FnOnce(&str) -> Option<(String, u32)> + Send>;

#[derive(Clone)]
pub enum SecretUse {
    ReadEntry(VaultEntry),
    ReadNamed(String),
    Read(String),
    Write(String, Option<Sensitive>),
    ReadPrivateKey(String),
    ImportSshIdentity(PathBuf),
}

type UseResult = Result<Option<String>, VaultIssue>;

fn named_secret(vault: &Vault, name: &str) -> UseResult {
    let mut entries = vault.secrets.iter().filter(|s| s.label == name || s.key == name);
    let entry = entries.next().ok_or(VaultIssue::EntryMissing)?;
    if entries.next().is_some() { return Err(VaultIssue::EntryMissing); }
    Ok(Some(entry.value.clone()))
}
type Ask = Arc<dyn Fn(Option<VaultIssue>, Reply<Option<String>>) + Send + Sync>;

#[derive(Clone)]
pub struct WindowSecrets {
    store: Secrets,
    ask: Ask,
    cancel: Receiver<()>,
}

impl WindowSecrets {
    pub fn new(store: Secrets, ask: impl Fn(Option<VaultIssue>, Reply<Option<String>>) + Send + Sync + 'static) -> Self {
        Self { store, ask: Arc::new(ask), cancel: crossbeam_channel::never() }
    }

    pub fn until_closed(mut self, cancel: Receiver<()>) -> Self {
        self.cancel = cancel;
        self
    }

    pub fn use_secret(&self, action: SecretUse, done: impl FnOnce(UseResult) + Send + 'static) {
        self.attempt(action, None, Box::new(done));
    }

    fn attempt(&self, action: SecretUse, passphrase: Option<Sensitive>, done: Reply<UseResult>) {
        if self.cancel.try_recv().is_err_and(|e| e.is_disconnected()) {
            done(Err(VaultIssue::Locked));
            return;
        }
        let next = self.clone();
        self.store.use_secret(action.clone(), passphrase, self.cancel.clone(), move |result| match result {
            Err(issue @ (VaultIssue::Locked | VaultIssue::WrongPassphrase)) => {
                let ask = next.ask.clone();
                ask((issue == VaultIssue::WrongPassphrase).then_some(issue), Box::new(move |password| {
                    if let Some(password) = password {
                        next.attempt(action, Some(Sensitive::new(password)), done);
                    } else {
                        done(Err(VaultIssue::Locked));
                    }
                }));
            }
            result => done(result),
        });
    }

    fn wait(&self, action: SecretUse) -> UseResult {
        let (tx, rx) = bounded(1);
        self.use_secret(action, move |result| { let _ = tx.send(result); });
        crossbeam_channel::select_biased! {
            recv(self.cancel) -> _ => Err(VaultIssue::Locked),
            recv(rx) -> result => result.unwrap_or(Err(VaultIssue::Unavailable)),
        }
    }
}

impl SecretStore for WindowSecrets {
    fn get(&self, key: &str) -> Option<String> {
        self.wait(SecretUse::Read(key.to_owned())).ok().flatten()
    }

    fn set(&self, key: &str, value: &str) -> bool {
        self.wait(SecretUse::Write(key.to_owned(), Some(Sensitive::new(value.to_owned())))).is_ok()
    }

    fn delete(&self, key: &str) {
        let _ = self.wait(SecretUse::Write(key.to_owned(), None));
    }

    fn private_key(&self, id: &str) -> Option<String> {
        self.wait(SecretUse::ReadPrivateKey(id.to_owned())).ok().flatten()
    }
}

enum Request {
    Import(Box<Import>),
    Imported(Option<Sensitive>),
    Lock(Arc<std::sync::Mutex<Admission>>),
    Vault(VaultCommand, Reply<Result<VaultReply, VaultIssue>>),
    Manage(VaultAction, Option<Sensitive>, Reply<Result<VaultReply, VaultIssue>>),
    Read(String, Instant, Reply<Option<String>>),
    Use(SecretUse, Option<Sensitive>, Instant, Reply<UseResult>),
    ResolveKey(ResolveKey, Reply<UseResult>),
    SyncConfig(SyncConfig),
    Shutdown,
}

#[derive(Default)]
struct Admission {
    settings: std::sync::Weak<SettingsSlot>,
    locking: Vec<Reply<Result<VaultReply, VaultIssue>>>,
    retrying: bool,
}

#[derive(Clone)]
pub struct Secrets {
    tx: Sender<Request>,
    pending: Arc<std::sync::Mutex<Admission>>,
}

const SYSTEM_QUEUE: usize = 64;
const CONFIG_RESERVE: usize = 8;

pub struct VaultWorker {
    tx: Sender<Request>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for VaultWorker {
    fn drop(&mut self) {
        let _ = self.tx.send(Request::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Secrets {
    pub fn start(
        os: Arc<dyn SystemStore>,
        sealed: String,
        minutes: u32,
        persist: impl Fn(&str, &str, Option<&str>) -> bool + Send + 'static,
        notify: impl Fn(VaultUpdate) + Send + 'static,
    ) -> io::Result<(Self, VaultWorker)> {
        let (tx, rx) = unbounded();
        let mut store = Store {
            os, sealed, minutes, unlocked: None, preview: None, known: None,
            persist: Box::new(persist), notify: Box::new(notify),
        };
        let thread = thread::Builder::new().name("aster-vault".into()).spawn(move || store.run(rx))?;
        Ok((Self { tx: tx.clone(), pending: Arc::default() }, VaultWorker { tx, thread: Some(thread) }))
    }

    fn send(&self, request: Request) -> Option<Request> {
        let mut pending = self.pending.lock().unwrap();
        pending.settings = Default::default();
        if !pending.locking.is_empty() && !matches!(request, Request::SyncConfig(_)) { return Some(request); }
        let limit = if matches!(request, Request::SyncConfig(_)) { SYSTEM_QUEUE + CONFIG_RESERVE } else { SYSTEM_QUEUE };
        if self.tx.len() >= limit { return Some(request); }
        self.tx.send(request).err().map(|failed| failed.0)
    }

    pub fn save_settings(&self, writes: &mut crate::config_file::SettingsWrites, base: aster_core::config::Config, save: impl FnOnce(&str, aster_core::config::Config) -> Option<(String, u32)> + Send + 'static) -> bool {
        let mut pending = self.pending.lock().unwrap();
        if let Some(slot) = pending.settings.upgrade() {
            let mut scheduled = slot.lock().unwrap();
            if scheduled.is_some() {
                *scheduled = Some(Box::new(save));
                return true;
            }
        }
        if self.tx.len() >= SYSTEM_QUEUE + CONFIG_RESERVE {
            writes.unsent.get_or_insert_with(|| Box::new(base));
            return false;
        }
        let base = writes.unsent.take().map_or(base, |base| *base);
        let slot = Arc::new(SettingsSlot::new(Some(Box::new(save))));
        pending.settings = Arc::downgrade(&slot);
        self.tx.send(Request::SyncConfig(Box::new(move |sealed| {
            let save = slot.lock().unwrap().take()?;
            save(sealed, base)
        }))).is_ok()
    }
    pub fn command(&self, command: VaultCommand, done: impl FnOnce(Result<VaultReply, VaultIssue>) + Send + 'static) {
        if matches!(command, VaultCommand::Lock) {
            let mut pending = self.pending.lock().unwrap();
            pending.settings = Default::default();
            pending.locking.push(Box::new(done));
            if pending.locking.len() > 1 { return; }
            let sent = self.tx.send(Request::Lock(self.pending.clone()));
            let refused = if sent.is_err() { std::mem::take(&mut pending.locking) } else { Vec::new() };
            drop(pending);
            for done in refused { done(Err(VaultIssue::Unavailable)); }
            return;
        }
        if let Some(Request::Vault(_, done)) = self.send(Request::Vault(command, Box::new(done))) {
            done(Err(VaultIssue::Unavailable));
        }
    }

    fn import(&self, path: PathBuf, cancel: Receiver<()>, request: Request) {
        let job = Import {
            request, cancel, tx: self.tx.clone(),
            read: Box::new(move |stopped| key_import::read_key(&path, stopped)),
        };
        if let Some(Request::Import(job)) = self.send(Request::Import(Box::new(job))) {
            Import::reject(job.request, VaultIssue::Unavailable);
        }
    }

    pub fn manage(&self, action: VaultAction, passphrase: Option<String>, cancel: Receiver<()>, done: impl FnOnce(Result<VaultReply, VaultIssue>) + Send + 'static) {
        let request = Request::Manage(action, passphrase.map(Sensitive::new), Box::new(done));
        if let Request::Manage(VaultAction::Import { path, .. }, ..) = &request {
            self.import(PathBuf::from(path), cancel, request);
        } else if let Some(Request::Manage(action, _, done)) = self.send(request) {
            if let VaultAction::Replace { value, .. } = action { drop(Sensitive::new(value)); }
            done(Err(VaultIssue::Unavailable));
        }
    }

    fn use_secret(&self, action: SecretUse, passphrase: Option<Sensitive>, cancel: Receiver<()>, done: impl FnOnce(UseResult) + Send + 'static) {
        let request = Request::Use(action, passphrase, crate::system_reads::deadline(), Box::new(done));
        if let Request::Use(SecretUse::ImportSshIdentity(path), ..) = &request {
            self.import(path.clone(), cancel, request);
        } else if let Some(Request::Use(_, _, _, done)) = self.send(request) {
            done(Err(VaultIssue::Unavailable));
        }
    }

    pub fn reload_config(&self, load: SyncConfig, retry: impl FnOnce() + Send + 'static) -> bool {
        let mut pending = self.pending.lock().unwrap();
        if pending.retrying { return true; }
        pending.settings = Default::default();
        if self.tx.len() < SYSTEM_QUEUE + CONFIG_RESERVE {
            return self.tx.send(Request::SyncConfig(load)).is_ok();
        }
        let state = self.pending.clone();
        pending.retrying = self.tx.send(Request::SyncConfig(Box::new(move |_| {
            state.lock().unwrap().retrying = false;
            retry();
            None
        }))).is_ok();
        pending.retrying
    }

    pub fn sync_config(&self, load: impl FnOnce(&str) -> Option<(String, u32)> + Send + 'static) -> bool {
        self.send(Request::SyncConfig(Box::new(load))).is_none()
    }

    pub fn read(&self, key: String, done: impl FnOnce(Option<String>) + Send + 'static) {
        if let Some(Request::Read(_, _, done)) = self.send(Request::Read(key, crate::system_reads::deadline(), Box::new(done))) {
            done(None);
        }
    }

    pub(crate) fn resolve_key(&self, resolve: impl FnOnce() -> std::io::Result<Option<String>> + Send + 'static, done: impl FnOnce(UseResult) + Send + 'static) {
        if let Some(Request::ResolveKey(_, done)) = self.send(Request::ResolveKey(Box::new(resolve), Box::new(done))) {
            done(Err(VaultIssue::Unavailable));
        }
    }
}

type Persist = Box<dyn Fn(&str, &str, Option<&str>) -> bool + Send>;

pub type Sensitive = aster_vault::Zeroizing<String>;

struct Store {
    os: Arc<dyn SystemStore>,
    sealed: String,
    minutes: u32,
    unlocked: Option<(Vault, Sensitive, Instant)>,
    preview: Option<Vec<VaultEntry>>,
    known: Option<Vec<VaultEntry>>,
    persist: Persist,
    notify: Box<dyn Fn(VaultUpdate) + Send>,
}

fn lock_after(minutes: u32, unlocked: Instant, now: Instant) -> Duration {
    Duration::from_secs(u64::from(minutes) * 60).saturating_sub(now.saturating_duration_since(unlocked))
}

const LONGEST_WAIT: Duration = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(30) };

#[cfg(test)]
thread_local! {
    static SLEPT: std::cell::RefCell<Arc<std::sync::atomic::AtomicU64>> = std::cell::RefCell::default();
}

fn now_with_sleep() -> Instant {
    #[cfg(test)]
    let slept = Duration::from_secs(SLEPT.with_borrow(|seconds| seconds.load(std::sync::atomic::Ordering::Relaxed)));
    #[cfg(not(test))]
    let slept = <crate::Native as aster_platform::Platform>::slept();
    crate::config_file::now() + slept
}

fn metadata(vault: &Vault) -> Vec<VaultEntry> {
    vault.secrets.iter().map(|s| VaultEntry {
        kind: s.kind, key: s.key.clone(), label: s.label.clone(),
    }).collect()
}

fn open_vault(sealed: &str, passphrase: &str) -> Result<Vault, VaultIssue> {
    Vault::open(sealed, passphrase).map_err(crate::config_file::vault_issue)
}

impl Store {
    fn run(&mut self, rx: Receiver<Request>) {
        let mut imports = Reader::default();
        let mut reads = crate::system_reads::Reads::default();
        loop {
            let timeout = self.check_expiry(&mut imports).map(|remaining| remaining.min(LONGEST_WAIT));
            let request = if let Some(closed) = imports.window_closed() {
                let expiry = timeout.map_or_else(crossbeam_channel::never, crossbeam_channel::after);
                crossbeam_channel::select_biased! {
                    recv(closed) -> _ => { imports.cancel(); continue; }
                    recv(expiry) -> _ => continue,
                    recv(rx) -> result => result,
                }
            } else if let Some(remaining) = timeout {
                match rx.recv_timeout(remaining) {
                    Ok(request) => Ok(request),
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                }
            } else {
                rx.recv()
            };
            let Ok(request) = request else { break };
            let now = crate::config_file::now();
            let expiry = self.check_expiry(&mut imports).and_then(|remaining| now.checked_add(remaining));
            crate::config_file::limit_lock_wait(expiry);
            let (request, imported) = match request {
                Request::Import(job) => {
                    if self.sealed.is_empty() {
                        Import::reject(job.request, VaultIssue::NotConfigured);
                    } else if self.unlocked.is_none() && matches!(job.request, Request::Manage(..)) && self.preview.is_none() {
                        Import::reject(job.request, VaultIssue::Locked);
                    } else if self.minutes != 0 && self.unlocked.is_none() && matches!(job.request, Request::Use(..)) {
                        Import::reject(job.request, VaultIssue::ImportFailed);
                    } else if matches!(job.request, Request::Use(_, None, ..)) && self.minutes == 0 {
                        Import::reject(job.request, VaultIssue::Locked);
                    } else {
                        imports.start(*job);
                    }
                    continue;
                }
                Request::Imported(value) => {
                    let Some((request, value)) = imports.finish(value) else { continue; };
                    (request, Some(value))
                }
                request => (request, None),
            };
            match &request {
                Request::Lock(_) | Request::Vault(VaultCommand::Create(_), _) => reads.cancel(None),
                Request::Use(SecretUse::Write(key, _), ..) => reads.cancel(Some(key)),
                _ => {}
            }
            match request {
                Request::Lock(admission) => {
                    imports.cancel();
                    let replies = std::mem::take(&mut admission.lock().unwrap().locking);
                    let result = self.command(VaultCommand::Lock);
                    for done in replies { done(result.map(|()| VaultReply::Applied)); }
                }
                Request::Vault(command, done) => {
                    imports.cancel();
                    let result = self.command(command);
                    if let Err(issue) = result {
                        self.publish(Some(issue), false);
                    }
                    done(result.map(|()| VaultReply::Applied));
                }
                Request::Manage(action, passphrase, done) => done(self.manage(action, passphrase.as_deref().map(String::as_str), imported.as_deref().map(String::as_str))),
                Request::Read(key, until, done) if self.sealed.is_empty() => reads.submit(&self.os, key, until, done),
                Request::Read(key, _, done) => done(self.read(&key)),
                Request::Use(SecretUse::Read(key), _, until, done) if self.sealed.is_empty() => {
                    reads.submit(&self.os, key, until, Box::new(move |value| done(Ok(value))));
                }
                Request::Use(action, passphrase, _, done) => done(self.use_secret(action, passphrase.as_deref().map(String::as_str), imported.as_deref().map(String::as_str))),
                Request::ResolveKey(resolve, done) => done(resolve().map_err(|e| {
                    tracing::warn!("cannot resolve SSH password key: {e}");
                    VaultIssue::Unavailable
                })),
                Request::SyncConfig(load) => {
                    if let Some((sealed, minutes)) = load(&self.sealed) {
                        if self.sealed != sealed || self.minutes != minutes { imports.cancel(); }
                        let preview_closed = self.minutes != minutes && self.preview.take().is_some();
                        if self.minutes != minutes { self.known = None; }
                        self.minutes = minutes;
                        if self.sealed != sealed {
                            reads.cancel(None);
                            self.sealed = sealed;
                            self.unlocked = None;
                            self.preview = None;
                            self.known = None;
                            self.publish(None, true);
                        } else if preview_closed {
                            self.publish(None, false);
                        }
                    }
                }
                Request::Import(_) | Request::Imported(_) => unreachable!(),
                Request::Shutdown => break,
            }
        }
        imports.cancel();
        crate::config_file::limit_lock_wait(None);
    }

    fn check_expiry(&mut self, imports: &mut Reader) -> Option<Duration> {
        let (_, _, unlocked) = self.unlocked.as_ref()?;
        let remaining = lock_after(self.minutes, *unlocked, now_with_sleep());
        if remaining.is_zero() {
            imports.cancel();
            self.unlocked = None;
            self.publish(None, false);
            return None;
        }
        Some(remaining)
    }

    fn remember(&mut self, vault: Vault, passphrase: Sensitive) {
        if self.minutes == 0 {
            self.unlocked = None;
            let entries = metadata(&vault);
            self.known = Some(entries.clone());
            self.preview = Some(entries);
        } else {
            self.preview = None;
            self.known = None;
            self.unlocked = Some((vault, passphrase, now_with_sleep()));
        }
    }

    fn authenticated<'a>(&'a self, passphrase: Option<&str>, opened: &'a mut Option<Vault>) -> Result<&'a Vault, VaultIssue> {
        if let Some((vault, _, _)) = &self.unlocked {
            return Ok(vault);
        }
        let passphrase = passphrase.filter(|_| self.preview.is_some()).ok_or(VaultIssue::Locked)?;
        Ok(opened.insert(open_vault(&self.sealed, passphrase)?))
    }

    fn publish(&self, error: Option<VaultIssue>, changed: bool) {
        let mut entries = self.unlocked.as_ref().map(|(vault, _, _)| metadata(vault)).or_else(|| self.preview.clone()).unwrap_or_default();
        entries.retain(|entry| !entry.key.starts_with("key-index:"));
        (self.notify)(VaultUpdate {
            view: VaultView { configured: !self.sealed.is_empty(), unlocked: self.unlocked.is_some() || self.preview.is_some(), entries, error },
            sealed: changed.then(|| self.sealed.clone()),
        });
    }

    fn read(&self, key: &str) -> Option<String> {
        if self.sealed.is_empty() {
            return self.os.get(key);
        }
        Self::lookup(&self.unlocked.as_ref()?.0, key).map(str::to_owned)
    }

    fn lookup<'a>(vault: &'a Vault, key: &str) -> Option<&'a str> {
        match key.strip_prefix("key-file:") {
            Some(fingerprint_or_label) => vault.key_file(fingerprint_or_label).or_else(|| {
                if !fingerprint_or_label.starts_with("SHA256:") {
                    return None;
                }
                vault.secrets.iter().filter(|entry| entry.kind == SecretKind::KeyFile).find_map(|entry| {
                    (aster_ssh::secrets::private_key_fingerprint(&entry.value).as_deref() == Some(fingerprint_or_label)).then_some(entry.value.as_str())
                })
            }),
            None => vault.get(kind_for_key(key), key),
        }
    }

    fn use_secret(&mut self, action: SecretUse, passphrase: Option<&str>, imported: Option<&str>) -> UseResult {
        let locked_write = !self.sealed.is_empty() && self.unlocked.is_none() && matches!(action, SecretUse::Write(..));
        if !locked_write && (self.minutes != 0 || self.sealed.is_empty()) {
            return match action {
                item @ (SecretUse::ReadEntry(_) | SecretUse::ReadNamed(_)) => {
                    if self.sealed.is_empty() { return Err(VaultIssue::NotConfigured); }
                    let opened;
                    let vault = if let Some((vault, _, _)) = &self.unlocked { vault } else {
                        opened = open_vault(&self.sealed, passphrase.ok_or(VaultIssue::Locked)?)?;
                        &opened
                    };
                    match item {
                        SecretUse::ReadNamed(name) => named_secret(vault, &name),
                        SecretUse::ReadEntry(entry) => vault.get(entry.kind, &entry.key).map(|s| Some(s.to_owned())).ok_or(VaultIssue::EntryMissing),
                        _ => unreachable!(),
                    }
                }
                SecretUse::Read(key) => Ok(self.read(&key)),
                SecretUse::Write(key, value) => self.write(key, value).then_some(None).ok_or(VaultIssue::SaveFailed),
                SecretUse::ReadPrivateKey(id) => Ok(self.unlocked.as_ref().and_then(|(vault, _, _)| vault.key_file(&id)).map(str::to_owned)),
                SecretUse::ImportSshIdentity(path) => {
                    if self.unlocked.is_none() {
                        return Err(if self.sealed.is_empty() { VaultIssue::NotConfigured } else { VaultIssue::ImportFailed });
                    }
                    let (id, encoded) = ssh_identity(&path, imported).ok_or(VaultIssue::ImportFailed)?;
                    self.edit(SecretKind::KeyFile, &key_file_key(&id), Some(encoded))?;
                    Ok(Some(id))
                }
            };
        }
        if let SecretUse::Read(key) = &action {
            if self.known.as_ref().is_some_and(|entries| {
                !key.starts_with("key-file:") && !entries.iter().any(|entry| &entry.key == key)
            }) {
                return Ok(None);
            }
        }
        let passphrase = passphrase.ok_or(VaultIssue::Locked)?;
        let mut vault = open_vault(&self.sealed, passphrase)?;
        let (result, changed) = match action {
            SecretUse::ReadNamed(name) => (named_secret(&vault, &name)?, false),
            SecretUse::ReadEntry(entry) => (Some(vault.get(entry.kind, &entry.key).ok_or(VaultIssue::EntryMissing)?.to_owned()), false),
            SecretUse::Read(key) => (Self::lookup(&vault, &key).map(str::to_owned), false),
            SecretUse::ReadPrivateKey(id) => (vault.key_file(&id).map(str::to_owned), false),
            SecretUse::ImportSshIdentity(path) => {
                let (id, encoded) = ssh_identity(&path, imported).ok_or(VaultIssue::ImportFailed)?;
                let key = key_file_key(&id);
                let edited = vault.get(SecretKind::KeyFile, &key) != Some(encoded);
                vault.set(SecretKind::KeyFile, &key, encoded);
                (Some(id), edited)
            }
            SecretUse::Write(key, value) => {
                let kind = kind_for_key(&key);
                let edited = vault.get(kind, &key) != value.as_deref().map(String::as_str);
                match value {
                    Some(value) => vault.set(kind, &key, &value),
                    None => { vault.remove(kind, &key); }
                }
                (None, edited)
            }
        };
        if changed {
            self.save(vault.try_seal(passphrase), None)?;
        }
        let entries = metadata(&vault);
        self.known = Some(entries.clone());
        if self.preview.is_some() {
            self.preview = Some(entries);
        }
        if changed {
            self.publish(None, true);
        }
        Ok(result)
    }

    fn write(&mut self, key: String, value: Option<Sensitive>) -> bool {
        if self.sealed.is_empty() {
            return match value {
                Some(value) => self.os.set(&key, &value),
                None => self.os.try_delete(&key),
            };
        }
        match self.edit(kind_for_key(&key), &key, value.as_deref().map(String::as_str)) {
            Ok(()) => true,
            Err(issue) => {
                self.publish(Some(issue), false);
                false
            }
        }
    }

    fn save<E>(&mut self, result: Result<String, E>, rekey: Option<&str>) -> Result<(), VaultIssue> {
        let sealed = result.map_err(|_| VaultIssue::SaveFailed)?;
        if !(self.persist)(&self.sealed, &sealed, rekey) {
            return Err(VaultIssue::SaveFailed);
        }
        self.sealed = sealed;
        Ok(())
    }

    fn edit(&mut self, kind: SecretKind, key: &str, value: Option<&str>) -> Result<(), VaultIssue> {
        let (vault, passphrase, _) = self.unlocked.as_ref().ok_or(VaultIssue::Locked)?;
        if vault.get(kind, key) == value {
            return Ok(());
        }
        let mut next = vault.clone();
        match value {
            Some(value) => next.set(kind, key, value),
            None => { next.remove(kind, key); }
        }
        self.save(next.try_seal(passphrase), None)?;
        if let Some((vault, _, _)) = &mut self.unlocked {
            *vault = next;
        }
        self.publish(None, true);
        Ok(())
    }

    fn manage(&mut self, action: VaultAction, passphrase: Option<&str>, imported: Option<&str>) -> Result<VaultReply, VaultIssue> {
        let mut opened = None;
        let vault = self.authenticated(passphrase, &mut opened)?;
        let mut next = vault.clone();
        let entry = match &action {
            VaultAction::Show(entry) | VaultAction::Delete(entry)
            | VaultAction::Rename { entry, .. } | VaultAction::Replace { entry, .. }
            | VaultAction::Export { entry, .. } => Some(entry),
            VaultAction::Import { .. } => None,
        };
        let existing = entry.map(|entry| {
            next.secrets.iter_mut().find(|secret| secret.kind == entry.kind && secret.key == entry.key)
                .ok_or(VaultIssue::EntryMissing)
        }).transpose()?;
        match (action, existing) {
            (VaultAction::Show(_), Some(secret)) => return Ok(VaultReply::Value(secret.value.clone())),
            (VaultAction::Rename { label, .. }, Some(secret)) => {
                let label = label.trim();
                if label.is_empty() {
                    return Err(VaultIssue::EmptyLabel);
                }
                if secret.kind == SecretKind::KeyFile && vault.secrets.iter().any(|other| {
                    other.kind == SecretKind::KeyFile && other.key != secret.key
                        && (other.label == label || other.key == label || other.key.strip_prefix("key-file:") == Some(label))
                }) {
                    return Err(VaultIssue::DuplicateLabel);
                }
                secret.label = label.to_owned();
            }
            (VaultAction::Replace { value, .. }, Some(secret)) => secret.replace_value(value),
            (VaultAction::Export { path, .. }, Some(secret)) => {
                export_secret(&path, &secret.value).map_err(|_| VaultIssue::ExportFailed)?;
                return Ok(VaultReply::Applied);
            }
            (VaultAction::Import { label, .. }, _) => {
                let label = label.trim();
                if label.is_empty() {
                    return Err(VaultIssue::EmptyLabel);
                }
                if vault.key_file(label).is_some() {
                    return Err(VaultIssue::DuplicateLabel);
                }
                let value = imported.ok_or(VaultIssue::ImportFailed)?;
                next.set(SecretKind::KeyFile, &key_file_key(label), value);
            }
            (VaultAction::Delete(entry), _) => { next.remove(entry.kind, &entry.key); }
            _ => return Err(VaultIssue::EntryMissing),
        }
        if &next != vault {
            let password = self.unlocked.as_ref().map(|(_, password, _)| password.as_str()).or(passphrase).ok_or(VaultIssue::Locked)?;
            self.save(next.try_seal(password), None)?;
            if let Some((vault, _, _)) = &mut self.unlocked {
                *vault = next;
            } else {
                let entries = metadata(&next);
                self.known = Some(entries.clone());
                self.preview = Some(entries);
            }
            self.publish(None, true);
        }
        Ok(VaultReply::Applied)
    }

    fn command(&mut self, command: VaultCommand) -> Result<(), VaultIssue> {
        let changed = match command {
            VaultCommand::Create(passphrase) => {
                if !self.sealed.is_empty() {
                    return Err(VaultIssue::AlreadyConfigured);
                }
                if passphrase.is_empty() {
                    return Err(VaultIssue::EmptyPassphrase);
                }
                let vault = Vault::default();
                self.save(vault.try_seal(&passphrase), None)?;
                self.remember(vault, passphrase);
                true
            }
            VaultCommand::Unlock(passphrase) => {
                if self.sealed.is_empty() {
                    return Err(VaultIssue::NotConfigured);
                }
                let vault = open_vault(&self.sealed, &passphrase)?;
                self.remember(vault, passphrase);
                false
            }
            VaultCommand::Lock => {
                self.unlocked = None;
                self.preview = None;
                self.known = None;
                false
            }
            VaultCommand::Change { old, new } => {
                if self.unlocked.as_ref().is_some_and(|(_, passphrase, _)| old != *passphrase) {
                    return Err(VaultIssue::WrongPassphrase);
                }
                if new.is_empty() {
                    return Err(VaultIssue::EmptyPassphrase);
                }
                let mut opened = None;
                let vault = self.authenticated(Some(&old), &mut opened)?.clone();
                self.save(vault.try_seal(&new), Some(&new))?;
                if let Some((saved, passphrase, _)) = &mut self.unlocked {
                    *saved = vault;
                    *passphrase = new;
                } else {
                    let entries = metadata(&vault);
                    self.known = Some(entries.clone());
                    self.preview = Some(entries);
                }
                true
            }
            VaultCommand::Erase(passphrase) => {
                self.authenticated(passphrase.as_deref().map(String::as_str), &mut None)?;
                self.save(Ok::<_, ()>(String::new()), None)?;
                self.unlocked = None;
                self.preview = None;
                self.known = None;
                true
            }
        };
        self.publish(None, changed);
        Ok(())
    }
}

fn ssh_identity<'a>(path: &Path, imported: Option<&'a str>) -> Option<(String, &'a str)> {
    let encoded = imported?;
    Some((private_key_id(path.file_name()?.to_str()?, encoded)?, encoded))
}

fn export_secret(path: &str, value: &str) -> io::Result<()> {
    use std::io::Write;
    export_with(path, |file| file.write_all(value.as_bytes()).and_then(|()| file.sync_all()))
}

fn export_with(path: &str, write: impl FnOnce(&mut std::fs::File) -> io::Result<()>) -> io::Result<()> {
    use aster_platform::Platform;
    let mut file = crate::Native::create_private_file(Path::new(path))?;
    let result = write(&mut file);
    drop(file);
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

#[cfg(test)]
#[path = "../test/secrets.rs"]
mod tests;
