use aster_core::extension_error::ExtensionError as Error;
use crate::extension_package::{MAX_ARCHIVE, REMOVED_PREFIX, STAGING_PREFIX, Package};
use crate::extension_process::{CommandError, Process, Update};
use aster_core::config::CustomScheme;
use aster_core::extensions::{CatalogEntry, Installed, Reply, Request, Snapshot, Status, https_url};
use aster_ext::{Registry, ScanError};
use aster_platform::{Platform, WindowId};
use crossbeam_channel::{Sender, select_biased, unbounded};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{Read, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

const MANIFEST: &str = "extension.toml";

#[path = "extension_recovery.rs"]
pub(crate) mod recovery;

pub enum Event {
    Snapshot(Arc<Snapshot>),
    Actions { extension: String, source: crate::extension_actions::Source },
    Reply(WindowId, Reply),
    CommandFailed(WindowId, CommandError),
}

enum Input {
    Privacy(aster_core::config::Privacy),
    Watch(u64, Option<(crate::session::OutputReader, u64)>),
    Scan { disabled: Vec<String>, language: String },
    Request(WindowId, Request),
}

enum Download {
    Catalog(WindowId, String, Result<Vec<CatalogEntry>, Error>),
    Package(WindowId, CatalogEntry, Result<Vec<u8>, Error>),
}

pub struct Host(Sender<Input>, Arc<dyn Fn(Event) + Send + Sync>);

pub struct Worker(Option<JoinHandle<()>>);

struct Mounted {
    installed: Installed,
    generation: u64,
    enabled: bool,
    permission_status: Option<Status>,
    stream: Option<crate::extension_output::Stream>,
    process: Option<Process>,
}

impl Host {
    pub fn start<P: Platform>(root: Option<PathBuf>, post: impl Fn(Event) + Send + Sync + 'static) -> std::io::Result<(Self, Worker)> {
        let post = Arc::new(post);
        let fallback = post.clone();
        let (input, requests) = unbounded();
        let (updates, process_events) = unbounded();
        let (downloaded, downloads) = unbounded();
        let worker = thread::Builder::new().name("aster-extensions".into()).spawn(move || {
            let mut state = State::default();
            let mut work = crate::extension_output::Schedule::new();
            let mut sources = crate::extension_output::Sources::new();
            let mut privacy = aster_core::config::Privacy::default();
            let mut patterns = None;
            loop {
                work.enable(&sources, state.mounted.values().any(|e| e.stream.is_some()));
                let tick = work.next().map_or_else(crossbeam_channel::never, crossbeam_channel::at);
                select_biased! {
                    recv(tick) -> _ => {
                        let now = std::time::Instant::now();
                        work.prepare(&sources, now);
                        for entry in state.mounted.values_mut() {
                            if let (Some(stream), Some(process)) = (&mut entry.stream, &entry.process) {
                                stream.dispatch(&sources, &mut work, patterns.as_deref(), now, |p, text, dropped| process.output(p, text, dropped));
                            }
                        }
                    }
                    recv(work.events) -> _ => work.notified(std::time::Instant::now()),
                    recv(requests) -> request => match request {
                        Ok(Input::Privacy(next)) => {
                            if privacy != next {
                                for stream in state.mounted.values_mut().filter_map(|e| e.stream.as_mut()) { stream.privacy_changed(); }
                                work.privacy_changed();
                                privacy = next;
                                patterns = privacy.patterns();
                            }
                        }
                        Ok(Input::Watch(pane, reader)) => {
                            let stale: Vec<_> = sources.iter().filter_map(|(&id, reader)| (reader.strong_count() == 0).then_some(id)).collect();
                            for id in stale {
                                if let Some(old) = sources.remove(&id) { work.forget(id, &old); }
                                for stream in state.mounted.values_mut().filter_map(|e| e.stream.as_mut()) { stream.watch(id, None); }
                            }
                            let pos = reader.as_ref().map(|r| r.1);
                            if let Some(old) = sources.remove(&pane) { work.forget(pane, &old); }
                            if let Some((reader, _)) = reader {
                                work.watch(pane, &reader);
                                sources.insert(pane, reader);
                            }
                            for stream in state.mounted.values_mut().filter_map(|e| e.stream.as_mut()) { stream.watch(pane, pos); }
                        }
                        Ok(Input::Scan { disabled, language }) => {
                            state.disabled = disabled;
                            state.language = language;
                            state.reconcile::<P>(root.as_deref(), &updates);
                            post(state.snapshot());
                        }
                        Ok(Input::Request(window, Request::Run { extension, command, title, cwd, cwd_pid })) => {
                            let cwd = cwd.or_else(|| cwd_pid.and_then(crate::process_folder::current::<P>));
                            let failed = post.clone();
                            if let Err(error) = state.run(&extension, &command, &title, cwd.as_deref(), move || failed(Event::CommandFailed(window, CommandError::Stopped))) {
                                post(Event::CommandFailed(window, error));
                            }
                        }
                        Ok(Input::Request(window, Request::Catalog(url))) => {
                            let reply_url = url.clone();
                            if let Err(error) = fetch(&downloaded, move || {
                                let result = download::<P>(&url, 1024 * 1024).and_then(|bytes| catalog(&bytes));
                                Download::Catalog(window, url, result)
                            }) {
                                post(Event::Reply(window, Reply::Catalog { url: reply_url, result: Err(Error::Io(error).message()) }));
                            }
                        }
                        Ok(Input::Request(window, Request::InstallCatalog(entry))) => {
                            if let Err(error) = fetch(&downloaded, move || {
                                let result = download::<P>(&entry.url, MAX_ARCHIVE);
                                Download::Package(window, entry, result)
                            }) {
                                post(Event::Reply(window, Reply::Operation(Err(Error::Io(error).message()))));
                            }
                        }
                        Ok(Input::Request(window, Request::InstallFile(path))) => {
                            let result = read_archive(&path).and_then(|bytes| state.install(root.as_deref(), &bytes, None));
                            state.reconcile::<P>(root.as_deref(), &updates);
                            post(state.snapshot());
                            post(Event::Reply(window, Reply::Operation(result.map_err(|e| e.message()))));
                        }
                        Ok(Input::Request(window, Request::Permissions(grant, allow))) => {
                            let result = state.decide(root.as_deref(), grant, allow);
                            state.reconcile::<P>(root.as_deref(), &updates);
                            post(state.snapshot());
                            post(Event::Reply(window, Reply::Operation(result.map_err(|e| e.message()))));
                        }
                        Ok(Input::Request(window, Request::Remove(id))) => {
                            let result = state.remove(root.as_deref(), &id);
                            state.reconcile::<P>(root.as_deref(), &updates);
                            post(state.snapshot());
                            post(Event::Reply(window, Reply::Operation(result.map_err(|e| e.message()))));
                        }
                        Ok(Input::Request(window, Request::OpenFolder(id))) => {
                            if let Err(error) = state.open_folder::<P>(root.as_deref(), id.as_deref()) {
                                post(Event::Reply(window, Reply::Operation(Err(error.message()))));
                            }
                        }
                        Err(_) => break,
                    },
                    recv(downloads) -> event => match event {
                        Ok(Download::Catalog(window, url, result)) => post(Event::Reply(window, Reply::Catalog { url, result: result.map_err(|e| e.message()) })),
                        Ok(Download::Package(window, entry, bytes)) => {
                            let result = bytes.and_then(|bytes| state.install(root.as_deref(), &bytes, Some((&entry.id, &entry.version))));
                            state.reconcile::<P>(root.as_deref(), &updates);
                            post(state.snapshot());
                            post(Event::Reply(window, Reply::Operation(result.map_err(|e| e.message()))));
                        }
                        Err(_) => {}
                    },
                    recv(process_events) -> event => {
                        let Ok((extension, generation, update)) = event else { continue };
                        let Some(entry) = state.mounted.get_mut(&extension).filter(|entry| entry.generation == generation) else { continue };
                        match update {
                            Update::Ready(profiles) => {
                                entry.installed.profiles = profiles.into_iter().filter(|p| !p.name.trim().is_empty() && !p.command.trim().is_empty()).collect();
                                entry.installed.status = Status::Running;
                                if entry.installed.manifest.requested().contains(&aster_ext::Permission::PaneOutput) { entry.stream = Some(crate::extension_output::Stream::subscribe(&sources)); }
                            }
                            Update::Failed(error) => {
                                entry.installed.profiles.clear();
                                entry.installed.status = Status::Failed(error);
                                entry.stream = None;
                                entry.process.take();
                            }
                            Update::Actions(source) => {
                                post(Event::Actions { extension, source });
                                continue;
                            }
                        }
                        post(state.snapshot());
                    }
                }
            }
            stop_all(state.mounted.into_values());
        })?;
        Ok((Self(input, fallback), Worker(Some(worker))))
    }

    pub fn watch(&self, pane: u64, reader: Option<(crate::session::OutputReader, u64)>) { let _ = self.0.send(Input::Watch(pane, reader)); }

    pub fn scan(&self, disabled: Vec<String>, language: String) {
        let _ = self.0.send(Input::Scan { disabled, language });
    }

    pub fn privacy(&self, privacy: &aster_core::config::Privacy) { let _ = self.0.send(Input::Privacy(privacy.clone())); }

    pub fn send(&self, window: WindowId, request: Request) {
        if let Err(crossbeam_channel::SendError(Input::Request(_, Request::Run { .. }))) = self.0.send(Input::Request(window, request)) {
            (self.1)(Event::CommandFailed(window, CommandError::Stopped));
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(worker) = self.0.take() {
            let _ = worker.join();
        }
    }
}

fn stop_all(entries: impl IntoIterator<Item = Mounted>) {
    let mut processes: Vec<_> = entries.into_iter().filter_map(|entry| entry.process).collect();
    for process in &mut processes {
        process.stop();
    }
    for process in processes {
        let _ = process.thread.join();
    }
}

#[derive(Default)]
struct State {
    mounted: BTreeMap<String, Mounted>,
    errors: Vec<ScanError>,
    generation: u64,
    disabled: Vec<String>,
    language: String,
}

impl State {
    fn reconcile<P: Platform>(&mut self, root: Option<&Path>, updates: &Sender<(String, u64, Update)>) {
        let registry = root.map(|root| scan(root, &self.disabled)).unwrap_or_default();
        self.errors = registry.errors;
        let mut previous = std::mem::take(&mut self.mounted);
        for entry in registry.entries {
            let id = entry.manifest.id.clone();
            let permission_status = crate::extension_grants::status(root, &entry.manifest);
            let schemes = if entry.enabled && permission_status.is_none() { load_schemes(&entry, &mut self.errors) } else { Vec::new() };
            if previous.get(&id).is_some_and(|old| old.installed.directory == entry.directory
                && old.installed.manifest == entry.manifest && old.enabled == entry.enabled && old.permission_status == permission_status) {
                let mut old = previous.remove(&id).unwrap();
                old.installed.schemes = schemes;
                self.mounted.insert(id, old);
                continue;
            }
            stop_all(previous.remove(&id));
            self.generation += 1;
            let mut installed = Installed { manifest: entry.manifest, directory: entry.directory, status: Status::Stopped, schemes, profiles: Vec::new() };
            let mut process = None;
            if let Some(status) = &permission_status { installed.status = status.clone(); }
            else if entry.enabled && installed.manifest.command.is_some() {
                match Process::start::<P>(&installed, self.generation, self.language.clone(), updates.clone()) {
                    Ok(started) => {
                        process = Some(started);
                        installed.status = Status::Starting;
                    }
                    Err(error) => installed.status = Status::Failed(Error::Io(error).message()),
                }
            }
            self.mounted.insert(id, Mounted { installed, generation: self.generation, enabled: entry.enabled, permission_status, stream: None, process });
        }
        stop_all(previous.into_values());
    }

    fn decide(&self, root: Option<&Path>, grant: aster_core::extensions::Grant, allow: bool) -> Result<(), Error> {
        let current = self.mounted.get(&grant.id).ok_or(Error::NotInstalled)?;
        if grant != (&current.installed.manifest).into() { return Err(Error::Permission); }
        crate::extension_grants::save(root, &grant, allow).map_err(Error::Io)
    }

    fn snapshot(&self) -> Event {
        Event::Snapshot(Arc::new(Snapshot {
            installed: self.mounted.values().map(|entry| entry.installed.clone()).collect(), errors: self.errors.clone(),
        }))
    }

    fn run(&self, extension: &str, command: &str, title: &str, cwd: Option<&str>, failed: impl FnOnce() + Send + 'static) -> Result<(), CommandError> {
        let entry = self.mounted.get(extension).ok_or(CommandError::Missing)?;
        if entry.permission_status.is_some() || !entry.installed.manifest.requested().contains(&aster_ext::Permission::CommandRun) {
            return Err(CommandError::Permission);
        }
        if entry.installed.status != Status::Running || !entry.installed.manifest.commands.iter().any(|item| item.id == command) {
            return Err(CommandError::Stopped);
        }
        entry.process.as_ref().ok_or(CommandError::Stopped)?.send(command, title, cwd, failed)
    }

    fn install(&mut self, root: Option<&Path>, bytes: &[u8], expected: Option<(&str, &str)>) -> Result<(), Error> {
        let root = root.ok_or(Error::Folder)?;
        let package = Package::read(bytes)?;
        let id = package.manifest.id.clone();
        let _lock = recovery::lock(root)?;
        let registry = scan_locked(root, &self.disabled);
        if registry.duplicate_ids.contains(&id) {
            return Err(Error::DuplicateId(id));
        }
        let existing = registry.entries.iter().find(|entry| entry.manifest.id == id);
        package.check_version(existing.map(|entry| entry.manifest.version.as_str()), expected)?;
        let destination = existing.map_or_else(|| root.join(&id), |entry| entry.directory.clone());
        let stage = package.stage(root)?;
        stop_all(self.mounted.remove(&id));
        stage.place(root, &destination, existing.is_some())?;
        if let Some(previous) = existing {
            if let Err(error) = crate::extension_grants::take(Some(root), &(&previous.manifest).into()) { tracing::warn!("permissions of the previous {id} version: {error}"); }
        }
        Ok(())
    }

    fn remove(&mut self, root: Option<&Path>, id: &str) -> Result<(), Error> {
        let root = root.ok_or(Error::Folder)?;
        let _lock = recovery::lock(root)?;
        let path = self.directory(id)?.to_owned();
        if !direct_subdirectory(root, &path) {
            return Err(Error::Outside);
        }
        let manifest = aster_ext::Manifest::parse_checked(&read_text(&path, MANIFEST)?).map_err(Error::Manifest)?;
        if manifest.id != id { return Err(Error::Changed); }
        stop_all(self.mounted.remove(id));
        let grant = aster_core::extensions::Grant::from(&manifest);
        let record = crate::extension_grants::take(Some(root), &grant)?;
        crate::extension_package::discard(root, &path).inspect_err(|_| {
            let Some(record) = &record else { return };
            if let Err(error) = crate::extension_grants::restore(Some(root), &grant, record) { tracing::warn!("permissions of {id}: {error}"); }
        })
    }

    fn open_folder<P: Platform>(&self, root: Option<&Path>, id: Option<&str>) -> Result<(), Error> {
        let root = root.ok_or(Error::Folder)?;
        fs::create_dir_all(root)?;
        let path = match id { Some(id) => self.directory(id)?, None => root };
        P::open(&path.to_string_lossy());
        Ok(())
    }

    fn directory(&self, id: &str) -> Result<&Path, Error> {
        self.mounted.get(id).map(|entry| entry.installed.directory.as_path()).ok_or(Error::NotInstalled)
    }
}

fn fetch(out: &Sender<Download>, job: impl FnOnce() -> Download + Send + 'static) -> std::io::Result<()> {
    let out = out.clone();
    thread::Builder::new().name("aster-extension-download".into()).spawn(move || {
        let _ = out.send(job());
    }).map(|_| ())
}

fn download<P: Platform>(url: &str, limit: u64) -> Result<Vec<u8>, Error> {
    if !https_url(url) { return Err(Error::Https); }
    let mut body = aster_platform::http::Body::new(limit);
    body.receive(&mut |_, _| true, |out, report| P::download(url, out, report)).map_err(|error| {
        if error.code == aster_platform::http::TOO_LARGE { Error::DownloadSize } else { Error::Download(error.localized()) }
    })?;
    Ok(body.into_bytes())
}

fn read_archive(path: &Path) -> Result<Vec<u8>, Error> {
    if !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("zip")) {
        return Err(Error::Zip);
    }
    let mut bytes = Vec::new();
    fs::File::open(path).and_then(|file| file.take(MAX_ARCHIVE + 1).read_to_end(&mut bytes))?;
    Ok(bytes)
}

fn catalog(bytes: &[u8]) -> Result<Vec<CatalogEntry>, Error> {
    let mut entries: Vec<CatalogEntry> = serde_json::from_slice(bytes).map_err(|e| Error::Catalog(e.to_string()))?;
    let mut ids = HashSet::new();
    for entry in &entries {
        if !aster_ext::valid_id(&entry.id) || entry.name.trim().is_empty() || entry.version.trim().is_empty()
            || !https_url(&entry.url) || !ids.insert(&entry.id) {
            return Err(Error::InvalidCatalog(entry.id.clone()));
        }
    }
    entries.sort_by_cached_key(|entry| entry.name.to_lowercase());
    Ok(entries)
}

fn direct_subdirectory(root: &Path, directory: &Path) -> bool {
    let Ok(root) = root.canonicalize() else { return false };
    directory.canonicalize().is_ok_and(|path| path.parent() == Some(root.as_path()) && path.file_name() == directory.file_name())
}

fn scan(root: &Path, disabled: &[String]) -> Registry {
    if let Err(error) = root.symlink_metadata() {
        if error.kind() == ErrorKind::NotFound { return Registry::default(); }
    }
    let _lock = match recovery::lock(root) {
        Ok(lock) => lock,
        Err(error) => return Registry { errors: vec![ScanError { directory: root.into(), error: Error::Io(error).message() }], ..Registry::default() },
    };
    scan_locked(root, disabled)
}

fn scan_locked(root: &Path, disabled: &[String]) -> Registry {
    let dirs = match fs::read_dir(root) {
        Ok(dirs) => dirs,
        Err(error) if error.kind() == ErrorKind::NotFound => return Registry::default(),
        Err(error) => return Registry { errors: vec![ScanError { directory: root.into(), error: Error::Io(error).message() }], ..Registry::default() },
    };
    let mut sources = Vec::new();
    let mut backups = Vec::new();
    let mut errors = Vec::new();
    for dir in dirs {
        let path = match dir {
            Ok(dir) if dir.file_type().is_ok_and(|kind| kind.is_dir() && !kind.is_symlink()) => dir.path(),
            Ok(_) => continue,
            Err(error) => {
                errors.push(ScanError { directory: root.into(), error: Error::Io(error).message() });
                continue;
            }
        };
        if path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(recovery::PREFIX)) {
            backups.push(path);
            continue;
        }
        if path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(REMOVED_PREFIX)) {
            if let Err(error) = fs::remove_dir_all(&path) { tracing::warn!("{}: {error}", path.display()); }
            continue;
        }
        if path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(STAGING_PREFIX)) || !direct_subdirectory(root, &path) {
            continue;
        }
        match read_text(&path, MANIFEST) {
            Ok(text) => sources.push((path, text)),
            Err(error) => errors.push(ScanError { directory: path, error: error.message() }),
        }
    }
    recovery::recover(root, backups, &mut sources, &mut errors);
    let mut registry = Registry::scan_with(sources, disabled, |error| Error::Manifest(error).message());
    registry.errors.append(&mut errors);
    registry
}

fn load_schemes(entry: &aster_ext::Entry, errors: &mut Vec<ScanError>) -> Vec<CustomScheme> {
    entry.manifest.schemes.iter().filter_map(|scheme| {
        match read_text(&entry.directory, &scheme.file).and_then(|text| toml::from_str::<CustomScheme>(&text).map_err(|_| Error::Scheme(scheme.file.clone()))) {
            Ok(scheme) if !scheme.name.trim().is_empty() && scheme.palette().is_some() => Some(scheme),
            result => {
                let error = result.err().unwrap_or_else(|| Error::Scheme(scheme.file.clone())).message();
                errors.push(ScanError { directory: entry.directory.join(&scheme.file), error });
                None
            }
        }
    }).collect()
}

pub fn entry_path(directory: &Path, relative: &str) -> Result<PathBuf, Error> {
    aster_ext::relative_path(relative).map_err(|_| Error::Path(relative.into()))?;
    let base = directory.canonicalize()?;
    let file = relative.split(['/', '\\']).fold(base.clone(), |path, part| path.join(part))
        .canonicalize()?;
    if !file.starts_with(&base) || !file.is_file() {
        return Err(Error::OutsideFile(relative.into()));
    }
    Ok(file)
}

fn read_text(directory: &Path, relative: &str) -> Result<String, Error> {
    let file = fs::File::open(entry_path(directory, relative)?)?;
    let mut text = String::new();
    const LIMIT: u64 = 1024 * 1024;
    file.take(LIMIT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT { return Err(Error::FileSize(relative.into())); }
    Ok(text)
}

#[cfg(test)]
#[path = "../test/extensions.rs"]
mod tests;
