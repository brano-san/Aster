use aster_core::sync::{self, Backend, Direction, Entry, Issue, Operation, Preferences, Report};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const STORE_DIR: &str = "aster-sync";
const OPERATION_LIMIT: Duration = Duration::from_secs(300);
const WORKING_TREE: &str = "";

#[derive(Clone)]
pub struct Worker(crossbeam_channel::Sender<Request>);

struct Request(Preferences, Operation, Arc<AtomicBool>);

pub enum Event {
    Machine(String),
    Tick,
    Finished(Result<Report, Issue>),
}

fn baseline_target(preferences: &Preferences, primary: &str) -> u64 {
    let (folder, repository, _) = preferences.store_addresses();
    fingerprint((preferences.backend, folder.trim(), repository.trim(), primary, &preferences.parts))
}

fn matching_baseline(text: &str, prefs: &Preferences, primary: &str, target: u64) -> Option<Baseline> {
    let base: Baseline = serde_json::from_str(text).ok()?;
    (base.target == target || base.target == fingerprint((prefs.backend, prefs.folder.trim(), prefs.repository.trim(), primary, &prefs.parts))).then_some(base)
}

impl Worker {
    pub fn start<P: aster_platform::Platform>(path: Option<PathBuf>, access: Arc<Mutex<crate::config_file::ConfigAccess>>, post: impl Fn(Event) + Send + 'static) -> io::Result<Self> {
        let (tx, rx) = crossbeam_channel::unbounded::<Request>();
        std::thread::Builder::new().name("aster-sync".into()).spawn(move || {
            let machine = machine_name();
            post(Event::Machine(machine.clone()));
            let interval = Duration::from_secs(60);
            let mut next_tick = Instant::now() + interval;
            loop {
                if Instant::now() >= next_tick {
                    post(Event::Tick);
                    next_tick = Instant::now() + interval;
                }
                match rx.recv_deadline(next_tick) {
                    Ok(Request(preferences, operation, cancelled)) => {
                        let result = crate::command_output::within(OPERATION_LIMIT, move || cancelled.load(Ordering::Acquire), || {
                            crate::command_output::check().map_err(|_| Issue::Changed)?;
                            let path = path.as_deref().ok_or(Issue::Unavailable)?;
                            if preferences.backend == Backend::Https {
                                crate::https_sync::perform::<P>(path, &access, &machine, &preferences, operation)
                            } else {
                                perform(path, &access, &machine, &preferences, operation)
                            }
                        });
                        post(Event::Finished(result));
                    }
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                }
            }
        })?;
        Ok(Self(tx))
    }

    pub fn request(&self, preferences: Preferences, operation: Operation, cancelled: Arc<AtomicBool>) -> bool {
        self.0.send(Request(preferences, operation, cancelled)).is_ok()
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Baseline {
    target: u64,
    local: u64,
    remote: Option<u64>,
    #[serde(default)]
    saved: Option<u64>,
    #[serde(default)]
    sections: Option<sync::Sections>,
    #[serde(default)]
    place: Option<u64>,
    #[serde(default)]
    known: sync::Known,
    #[serde(default)]
    refused: bool,
}

pub(crate) fn withheld(refused: bool, saved: Option<u64>, now: u64) -> bool { refused && saved.is_some_and(|saved| now.abs_diff(saved) < 3600) }

pub(crate) fn declined<T>(written: &Result<T, Issue>) -> bool {
    let Err(issue @ (Issue::Http(403 | 405) | Issue::Denied(_) | Issue::Git("push" | "commit"))) = written else { return false };
    tracing::warn!("the sync store refused a write: {}", issue.message());
    true
}

fn write_baseline(path: &Path, base: &Baseline) -> Result<(), Issue> {
    atomic_write(path, &serde_json::to_string(base).map_err(|_| Issue::Unavailable)?)
}

fn fingerprint(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn forget(sent: &Path) -> Result<(), Issue> {
    match fs::remove_file(sent) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

fn conflict_copy(store: &Store, name: &str, snapshot: &str, machine: &str, now: u64) -> Result<String, Issue> {
    let mut end = name.len().min(180);
    while !name.is_char_boundary(end) { end -= 1; }
    let base = sync::conflict_name(&name[..end], now);
    for number in 1..=999 {
        let name = if number == 1 { base.clone() } else { format!("{base} ({number})") };
        match store.write(&name, snapshot, true, machine) {
            Ok(()) => return Ok(name),
            Err(Issue::Exists) => {
                if store.read(&name)?.is_some_and(|existing| sync::same_snapshot(&existing, snapshot)) { return Ok(name); }
            }
            Err(error) => return Err(error),
        }
    }
    Err(Issue::Exists)
}

fn perform(path: &Path, access: &Mutex<crate::config_file::ConfigAccess>, machine: &str, preferences: &Preferences, operation: Operation) -> Result<Report, Issue> {
    let (report, unpublished) = pass(path, access, machine, preferences, operation)?;
    if !unpublished { return Ok(report); }
    Ok(match pass(path, access, machine, preferences, Operation::Automatic) {
        Ok((next, _)) => followed(report, next),
        Err(error) => {
            tracing::warn!("sections kept during sync are not sent yet: {}", error.message());
            report
        }
    })
}

pub(crate) fn followed(first: Report, next: Report) -> Report {
    Report {
        saved: next.saved.or(first.saved),
        conflict: next.conflict.or(first.conflict),
        git_conflicts: [first.git_conflicts, next.git_conflicts].concat(),
        applied: first.applied || next.applied,
        ..next
    }
}

fn pass(path: &Path, access: &Mutex<crate::config_file::ConfigAccess>, machine: &str, preferences: &Preferences, operation: Operation) -> Result<(Report, bool), Issue> {
    let load = || {
        let (text, config) = crate::config_file::with_access(access, |guard| guard.load_sync(path))?;
        if !preferences.same_target(&config.sync) || operation == Operation::Automatic && !config.sync.automatic {
            return Err(Issue::Changed);
        }
        Ok(text)
    };
    let initial = if operation == Operation::List { None } else { Some(load()?) };
    let dir = path.parent().ok_or(Issue::Unavailable)?;
    let _git_lock = (preferences.backend == Backend::Git).then(|| lock_file(&dir.join("sync-repo.lock"))).transpose()?;
    let store = match preferences.backend {
        Backend::Folder => Store::folder(Path::new(preferences.folder.trim()))?,
        Backend::Git => Store::git(dir, preferences.repository.trim())?,
        Backend::Off | Backend::Https => return Err(Issue::Unavailable),
    };
    let mut report = Report { git_conflicts: store.recovered.clone(), ..Default::default() };
    let primary = preferences.name(machine);
    let state_path = dir.join("sync-state.json");
    let target = baseline_target(preferences, primary);
    let last_success = || read(&state_path).ok().flatten().as_deref().and_then(|text| matching_baseline(text, preferences, primary, target)).and_then(|base| base.saved);
    if operation == Operation::List {
        report.entries = store.list()?;
        report.synced = last_success();
        return Ok((report, false));
    }
    let local = if preferences.backend == Backend::Git { load()? } else { initial.ok_or(Issue::Unavailable)? };
    let now = seconds(SystemTime::now());
    if let Operation::Delete(name) = operation {
        store.delete(&name, machine)?;
        report.entries = store.list()?;
        report.synced = last_success();
        return Ok((report, false));
    }
    let parts = &preferences.parts;
    let sent_path = dir.join("sync-pending.json");
    let stored = store.read(primary)?;
    let place = Some(baseline_target(&Preferences { parts: Vec::new(), ..preferences.clone() }, primary));
    let (state_text, sent_text) = (read(&state_path)?, read(&sent_path)?);
    let checkout = stored.as_deref().map(fingerprint);
    let mut current_remote = match stored.as_deref() {
        Some(text) if store.git && text.contains("\r\n") => Some(fingerprint(text.replace("\r\n", "\n"))),
        _ => checkout,
    };
    let recorded = |text: Option<String>| text.and_then(|text| matching_baseline(&text, preferences, primary, target).map(|base| Baseline { target, ..base })
        .or_else(|| serde_json::from_str::<Baseline>(&text).ok().filter(|base| base.place == place)))
        .map(|mut base| {
            if base.remote == checkout { base.remote = current_remote; }
            base
        });
    let sent = recorded(sent_text).filter(|sent| sent.remote.is_some() && sent.remote == current_remote);
    let received = sent.is_some();
    let record = sent.or_else(|| recorded(state_text));
    let base = record.as_ref().filter(|base| base.target == target);
    let known = record.as_ref().filter(|base| base.place == place).map(|base| &base.known);
    let accepted = matches!(operation, Operation::Download(_));
    let origin = new_origin();
    let mark = |text: &str, sections: Option<&sync::Sections>| sync::extract_agreed(text, parts, sections).map(fingerprint).map_err(Issue::Snapshot);
    let ids = [current_remote, base.and_then(|base| base.remote)].map(|id| id.map(|id| id.to_string()).unwrap_or_default());
    let remember = |text: &str, sections: &sync::Sections| sync::remember(text, parts, sections, known, accepted).map_err(Issue::Snapshot);
    let agreed = base.map(|base| sync::Base { sections: base.sections.as_ref(), snapshot: &ids[1] });
    let plan = |remote: Option<&str>| sync::Plan::new(&local, remote.map(|text| sync::Snapshot { text, id: &ids[0] }), parts, agreed, known, &origin).map_err(Issue::Snapshot);
    let full = |replaced: Option<&str>| sync::full_snapshot(&local, replaced, parts, &origin, machine, now).map_err(Issue::Snapshot);
    let send = |plan: &sync::Plan| {
        let snapshot = plan.snapshot(machine, now).map_err(Issue::Snapshot)?;
        if let Some(sent) = record.as_ref().filter(|_| received) { write_baseline(&state_path, sent)?; }
        let sections = plan.sent();
        let known = remember(&local, &sections)?;
        write_baseline(&sent_path, &Baseline { target, local: mark(&local, Some(&sections))?, remote: Some(fingerprint(&snapshot)), saved: Some(now), sections: Some(sections), place, known, refused: false })?;
        Ok::<_, Issue>(snapshot)
    };
    let (mut unpublished, mut refused, mut offered) = (false, false, false);
    let (merged, sections) = match operation {
        Operation::Automatic => {
            let plan = plan(stored.as_deref())?;
            let edited = base.map(|base| Ok::<_, Issue>(mark(&local, base.sections.as_ref())? != base.local)).transpose()?;
            let direction = if stored.is_some() {
                plan.direction(edited.unwrap_or(false), base.is_some_and(|base| base.remote != current_remote))
            } else {
                sync::decide(edited.unwrap_or(false) || plan.unpublished, false)
            };
            let writes = matches!(direction, Direction::Upload | Direction::Conflict);
            let waits = writes && !plan.edited(edited.unwrap_or(false)) && (stored.is_some() || record.is_some());
            let withheld = waits && base.is_some_and(|base| (stored.is_none() || base.remote == current_remote) && withheld(base.refused, base.saved, now));
            let written = match direction {
                _ if withheld => Ok(()),
                Direction::Upload => {
                    let snapshot = send(&plan)?;
                    let written = store.write_snapshot(primary, &snapshot, false, machine, Some(stored.as_deref()));
                    if written.is_ok() { current_remote = Some(fingerprint(&snapshot)); }
                    written
                }
                Direction::Conflict => conflict_copy(&store, primary, &full(None)?, machine, now).map(|name| report.conflict = Some(name)),
                Direction::Download | Direction::Nothing => Ok(()),
            };
            refused = withheld || waits && declined(&written);
            if !refused { written?; }
            offered = refused && direction == Direction::Upload;
            match direction {
                _ if refused || direction == Direction::Nothing => {
                    let (merged, sections) = if refused { plan.undisputed } else { (plan.kept, plan.agreed) };
                    let quiet = (withheld || !refused) && !received && base.is_some_and(|base| edited == Some(false) && base.remote == current_remote && base.place == place && base.sections.as_ref() == Some(&sections));
                    if !quiet && (stored.is_some() || refused && !withheld) { report.saved = Some(now); }
                    (merged, sections)
                }
                Direction::Upload => {
                    report.saved = Some(now);
                    (plan.kept, plan.announced)
                }
                _ => {
                    report.applied = true;
                    report.saved = Some(now);
                    unpublished = plan.unpublished;
                    (plan.taken, plan.agreed)
                }
            }
        }
        Operation::Upload { name, new } if name == primary => {
            let plan = plan(stored.as_deref()).or_else(|_| plan(None))?;
            let snapshot = send(&plan)?;
            store.write_snapshot(&name, &snapshot, new, machine, Some(stored.as_deref()))?;
            current_remote = Some(fingerprint(&snapshot));
            report.saved = Some(now);
            (plan.kept, plan.announced)
        }
        Operation::Upload { name, new } => {
            let replaced = store.read(&name)?;
            store.write_snapshot(&name, &full(replaced.as_deref())?, new, machine, Some(replaced.as_deref()))?;
            current_remote = None;
            report.saved = Some(now);
            (local.clone(), Default::default())
        }
        Operation::Download(name) => {
            let own = name == primary;
            let remote = if own { stored } else { store.read(&name)? }.ok_or(Issue::Missing)?;
            report.applied = true;
            report.saved = Some(now);
            if own {
                let plan = plan(Some(&remote))?;
                unpublished = plan.unpublished && preferences.automatic;
                (plan.taken, plan.agreed)
            } else {
                current_remote = None;
                (sync::merge(&local, &remote, parts).map_err(Issue::Snapshot)?, Default::default())
            }
        }
        Operation::KeepLocal(_) => return Err(Issue::Changed),
        Operation::List | Operation::Delete(_) => unreachable!(),
    };
    report.applied |= merged != local;
    if let Some(saved) = report.saved {
        crate::command_output::check().map_err(|_| Issue::Changed)?;
        crate::config_file::with_access(access, |guard| guard.save_sync(path, &local, &merged)).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists { Issue::Changed } else { error.into() }
        })?;
        if current_remote.is_some() {
            let known = remember(&merged, &sections)?;
            let base = Baseline { target, local: mark(&merged, Some(&sections))?, remote: current_remote, saved: Some(saved), sections: Some(sections), place, known, refused };
            write_baseline(&state_path, &base)?;
            if !offered { forget(&sent_path)?; }
        } else if let Some(record) = record.as_ref().filter(|_| refused) {
            let sections = if base.is_some() { record.sections.clone() } else { Some(Default::default()) };
            let known = remember(&merged, sections.as_ref().unwrap_or(&Default::default()))?;
            write_baseline(&state_path, &Baseline { target, local: mark(&merged, sections.as_ref())?, remote: record.remote, saved: Some(saved), sections, place, known, refused })?;
        }
    }
    report.entries = store.list()?;
    report.synced = last_success();
    Ok((report, unpublished))
}

fn try_lock_file(path: &Path) -> io::Result<Option<fs::File>> {
    #[cfg(windows)]
    use aster_platform_windows::config_lock::try_lock;
    #[cfg(target_os = "linux")]
    use aster_platform_linux::config_lock::try_lock;
    try_lock(path)
}

fn lock_file(path: &Path) -> Result<fs::File, Issue> {
    loop {
        crate::command_output::check().map_err(|_| Issue::Changed)?;
        if let Some(lock) = try_lock_file(path)? {
            crate::command_output::check().map_err(|_| Issue::Changed)?;
            return Ok(lock);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

struct Store {
    root: PathBuf,
    git: bool,
    recovered: Vec<String>,
}

pub(crate) fn new_origin() -> String { format!("{:x}", unix_nanos()) }

fn unix_nanos() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn machine_name() -> String {
    local_hostname().unwrap_or_else(|| "Aster".into())
}

pub(crate) fn local_hostname() -> Option<String> {
    ["COMPUTERNAME", "HOSTNAME"].into_iter().find_map(|key| std::env::var(key).ok().filter(|v| sync::valid_name(v)))
        .or_else(|| fs::read_to_string("/etc/hostname").ok().map(|v| v.trim().into()).filter(|v: &String| sync::valid_name(v)))
}

fn git<I, S>(dir: &Path, operation: &'static str, args: I) -> Result<Output, Issue>
where I: IntoIterator<Item = S>, S: AsRef<std::ffi::OsStr> { git_indexed(dir, None, operation, args) }

fn git_indexed<I, S>(dir: &Path, index: Option<&Path>, operation: &'static str, args: I) -> Result<Output, Issue>
where I: IntoIterator<Item = S>, S: AsRef<std::ffi::OsStr> {
    #[cfg(windows)]
    use aster_platform_windows::Windows as Native;
    #[cfg(target_os = "linux")]
    use aster_platform_linux::Linux as Native;
    let mut command = crate::git_command::command::<Native>(dir);
    command.args(["-c", "protocol.ext.allow=never", "-c", "core.hooksPath=/dev/null", "-c", "core.autocrlf=false"])
        .args(args).env("GIT_TERMINAL_PROMPT", "0");
    for key in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"] { command.env_remove(key); }
    if let Some(index) = index { command.env("GIT_INDEX_FILE", index); }
    crate::command_output::run::<Native>(command).map_err(|error| if error.kind() == io::ErrorKind::NotFound { Issue::GitMissing } else { Issue::Git(operation) })
}

fn git_ok<I, S>(dir: &Path, operation: &'static str, args: I) -> Result<Output, Issue>
where I: IntoIterator<Item = S>, S: AsRef<std::ffi::OsStr> {
    let output = git(dir, operation, args)?;
    if output.status.success() { Ok(output) } else { Err(Issue::Git(operation)) }
}

fn clone_repo(dir: &Path, target: &Path, repository: &str) -> Result<(), Issue> {
    #[cfg(test)]
    if tests::INTERRUPT_CLONE.replace(false) {
        fs::create_dir_all(target)?;
        fs::write(target.join("incomplete"), [])?;
        return Err(Issue::Changed);
    }
    let folder = target.file_name().ok_or(Issue::StorePath)?;
    git_ok(dir, "clone", ["clone".as_ref(), "--".as_ref(), repository.as_ref(), folder])?;
    Ok(())
}

struct PendingCheckout {
    path: PathBuf,
    nonce: u128,
    owned: bool,
}

impl PendingCheckout {
    fn prepare(dir: &Path, repository: &str) -> Result<Self, Issue> {
        crate::command_output::check().map_err(|_| Issue::Changed)?;
        let nonce = unix_nanos();
        let path = dir.join(format!("sync-repo.pending.{nonce}"));
        fs::create_dir(&path)?;
        let pending = Self { path, nonce, owned: true };
        clone_repo(dir, &pending.path, repository)?;
        let metadata = pending.path.join(".git");
        ensure_dir(&metadata)?;
        if !metadata.is_dir() { return Err(Issue::StorePath); }
        ensure_dir(&pending.path.join(STORE_DIR))?;
        crate::command_output::check().map_err(|_| Issue::Changed)?;
        Ok(pending)
    }

    fn publish(mut self, root: &Path, replace: bool) -> Result<(), Issue> {
        crate::command_output::check().map_err(|_| Issue::Changed)?;
        if replace {
            replace_checkout(root, &self.path, self.nonce)?;
        } else {
            if root.try_exists()? { return Err(Issue::StoreChanged); }
            fs::rename(&self.path, root)?;
        }
        self.owned = false;
        Ok(())
    }
}

impl Drop for PendingCheckout {
    fn drop(&mut self) {
        if self.owned {
            if let Err(error) = fs::remove_dir_all(&self.path) {
                if error.kind() != io::ErrorKind::NotFound { tracing::warn!("unfinished checkout: {error}"); }
            }
        }
    }
}

fn replace_checkout(root: &Path, pending: &Path, nonce: u128) -> Result<(), Issue> {
    let previous = root.with_file_name(format!("sync-repo.previous.{nonce}"));
    fs::rename(root, &previous)?;
    if let Err(error) = fs::rename(pending, root) {
        let _ = fs::rename(previous, root);
        return Err(error.into());
    }
    Ok(())
}

fn git_head(root: &Path, reference: &str) -> Result<Option<String>, Issue> {
    let output = git(root, "rev-parse", ["rev-parse", "--verify", reference])?;
    Ok(output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().into()))
}

#[path = "sync_recovery.rs"]
mod recovery;

fn record(root: &Path, pathspec: &str, message: &str) -> Result<(), Issue> {
    git_ok(root, "add", ["add", "--force", "-A", "--", pathspec])?;
    let staged = git_ok(root, "diff", ["diff", "--cached", "--name-only", "--", pathspec])?;
    if !staged.stdout.is_empty() { git_ok(root, "commit", ["commit", "--only", "-m", message, "--", pathspec])?; }
    Ok(())
}

fn push_aside(root: &Path, staging: &Path, file: &str, text: Option<&str>, message: &str) -> Result<(), Issue> {
    if root.join(".git/index.lock").try_exists()? { return Err(Issue::Git("add")); }
    fs::create_dir(staging)?;
    let (draft, index) = (staging.join("snapshot"), staging.join("index"));
    let run = |operation, args: &[&str]| {
        let output = git_indexed(root, Some(&index), operation, args)?;
        if output.status.success() { Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned()) } else { Err(Issue::Git(operation)) }
    };
    let (head, tracked) = (git_head(root, "HEAD")?, git_head(root, "@{upstream}")?.is_some());
    if head.is_some() { run("add", &["read-tree", "HEAD"])?; }
    if let Some(text) = text {
        fs::write(&draft, text)?;
        let blob = run("add", &["hash-object", "-w", "--path", file, "--", &draft.to_string_lossy()])?;
        run("add", &["update-index", "--add", "--cacheinfo", &format!("100644,{blob},{file}")])?;
    } else {
        run("add", &["update-index", "--force-remove", "--", file])?;
    }
    let tree = run("add", &["write-tree"])?;
    let signed = git(root, "config", ["config", "--type=bool", "--get", "commit.gpgsign"])?.stdout.starts_with(b"true");
    let mut commit = vec!["commit-tree", "-m", message];
    if signed { commit.push("-S"); }
    if head.is_some() { commit.extend(["-p", "HEAD"]); }
    commit.push(&tree);
    let commit = run("commit", &commit)?;
    let branch = run("push", &["branch", "--show-current"])?;
    let pushed = git(root, "push", ["push", "--porcelain", "origin", &format!("{commit}:refs/heads/{branch}")])?;
    if !pushed.status.success() {
        return Err(if String::from_utf8_lossy(&pushed.stdout).contains("\t[rejected]") { Issue::StoreChanged } else { Issue::Git("push") });
    }
    git_ok(root, "merge", ["merge", "--ff-only", "--no-verify-signatures", "--quiet", &commit])?;
    if !tracked { git_ok(root, "branch", ["branch", "--quiet", &format!("--set-upstream-to=origin/{branch}")])?; }
    Ok(())
}

fn finish_changes(root: &Path) -> Result<(), Issue> {
    ensure_dir(&root.join(STORE_DIR))?;
    let snapshots = format!(":(glob){STORE_DIR}/*.toml");
    let unchanged = || git_ok(root, "status", ["--no-optional-locks", "status", "--porcelain", "--untracked-files=all", "--ignored", "--", &snapshots])
        .map(|status| status.stdout.is_empty());
    if unchanged()? { return Ok(()); }
    git_ok(root, "reset", ["reset", "--quiet", "--", &snapshots])?;
    restore_missing(root, &snapshots)?;
    if unchanged()? { return Ok(()); }
    record(root, &snapshots, &format!("{}: unfinished changes", machine_name()))
}

fn restore_missing(root: &Path, pathspec: &str) -> Result<(), Issue> {
    let missing = git_ok(root, "ls-files", ["ls-files", "--deleted", "-z", "--", pathspec])?.stdout;
    let missing: Vec<_> = std::str::from_utf8(&missing).map_err(|_| Issue::Git("ls-files"))?.split_terminator('\0').collect();
    for files in missing.chunks(64) {
        git_ok(root, "checkout-index", ["checkout-index", "--"].iter().chain(files))?;
    }
    Ok(())
}

fn snapshot_name(file: &str) -> Option<&str> {
    file.strip_prefix(STORE_DIR)?.strip_prefix('/')?.strip_suffix(".toml").filter(|name| sync::valid_name(name))
}

fn snapshot_files(root: &Path, revision: &str) -> Result<BTreeSet<String>, Issue> {
    let files = git_ok(root, "ls-tree", ["ls-tree", "-r", "--name-only", "-z", revision, "--", STORE_DIR])?.stdout;
    let files = std::str::from_utf8(&files).map_err(|_| Issue::Git("ls-tree"))?;
    Ok(files.split_terminator('\0').filter(|file| snapshot_name(file).is_some()).map(str::to_owned).collect())
}

fn has_abandoned_lock(metadata: &Path) -> Result<bool, Issue> {
    let mut folders = vec![metadata.to_owned(), metadata.join("refs")];
    let mut abandoned = false;
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                if folder != metadata { folders.push(entry.path()); }
                continue;
            }
            if entry.path().extension().is_none_or(|extension| extension != "lock") { continue; }
            let age = entry.metadata().and_then(|file| file.modified()).ok().and_then(|time| time.elapsed().ok());
            if age.is_none_or(|age| age < OPERATION_LIMIT) { return Ok(false); }
            abandoned = true;
        }
    }
    Ok(abandoned)
}

fn common_ancestor(root: &Path, local: &str, upstream: &str) -> Result<Option<String>, Issue> {
    let common = git(root, "merge-base", ["merge-base", local, upstream])?;
    match common.status.code() {
        Some(0) => Ok(Some(std::str::from_utf8(&common.stdout).map_err(|_| Issue::Git("merge-base"))?.trim().into())),
        Some(1) if common.stdout.is_empty() && common.stderr.is_empty() => Ok(None),
        _ => Err(Issue::Git("merge-base")),
    }
}

fn show(root: &Path, revision: &str, file: &str) -> Result<String, Issue> {
    let output = git_ok(root, "show", ["show", &format!("{revision}:{file}")])?;
    String::from_utf8(output.stdout).map_err(|_| Issue::Git("show"))
}

fn recover_checkout(dir: &Path, root: &Path, repository: &str, local: &str, upstream: &str) -> Result<Vec<String>, Issue> {
    let ancestor = common_ancestor(root, local, upstream)?;
    let ancestor = ancestor.as_deref();
    if ancestor.is_some_and(|base| base == local || base == upstream || base.is_empty()) { return Err(Issue::Git("pull")); }
    let changes = if let Some(base) = ancestor {
        git_ok(root, "diff", ["diff", "--name-status", "--no-renames", "-z", base, local, "--", STORE_DIR])?
    } else {
        git_ok(root, "ls-tree", ["ls-tree", "-r", "--name-only", "-z", local, "--", STORE_DIR])?
    };
    migrate_checkout(dir, root, repository, &changes.stdout, ancestor, local, |revision, file| show(root, revision, file))
}

fn replace_locked_checkout(dir: &Path, root: &Path, repository: &str) -> Result<Vec<String>, Issue> {
    let head = git_head(root, "HEAD")?;
    let ancestor = match (&head, git_head(root, "@{upstream}")?) {
        (Some(local), Some(upstream)) => common_ancestor(root, local, &upstream)?,
        _ => None,
    };
    let ancestor = ancestor.as_deref();
    let store = Store { root: root.join(STORE_DIR), git: true, recovered: Vec::new() };
    let mut current = BTreeMap::new();
    for entry in store.list()? {
        if let Some(text) = store.read(&entry.name)? { current.insert(format!("{STORE_DIR}/{}.toml", entry.name), text); }
    }
    if let Some(head) = &head {
        for file in snapshot_files(root, head)? {
            if let std::collections::btree_map::Entry::Vacant(missing) = current.entry(file) {
                let text = show(root, head, missing.key())?;
                missing.insert(text);
            }
        }
    }
    let known = ancestor.map(|base| snapshot_files(root, base)).transpose()?.unwrap_or_default();
    let mut changes = String::new();
    for file in &known {
        if !current.contains_key(file) { changes.push_str(&format!("D\0{file}\0")); }
    }
    for (file, text) in &current {
        if sync::metadata(text).is_err() { continue; }
        let status = if !known.contains(file) { "A" }
            else if ancestor.map(|base| show(root, base, file)).transpose()?.as_ref() != Some(text) { "M" }
            else { continue };
        if ancestor.is_some() { changes.push_str(&format!("{status}\0")); }
        changes.push_str(&format!("{file}\0"));
    }
    migrate_checkout(dir, root, repository, changes.as_bytes(), ancestor, WORKING_TREE, |revision, file| {
        if revision == WORKING_TREE { current.get(file).cloned().ok_or(Issue::StoreChanged) } else { show(root, revision, file) }
    })
}

fn migrate_checkout(dir: &Path, root: &Path, repository: &str, changes: &[u8], ancestor: Option<&str>, local: &str,
    read: impl FnMut(&str, &str) -> Result<String, Issue>) -> Result<Vec<String>, Issue> {
    let checkout = PendingCheckout::prepare(dir, repository)?;
    let pending = &checkout.path;
    for key in ["user.name", "user.email"] {
        let value = git(root, "config", ["config", "--local", "--get", key])?;
        if value.status.success() {
            git_ok(pending, "config", ["config", "--local", key, String::from_utf8_lossy(&value.stdout).trim_end()])?;
        }
    }
    let store = Store { root: pending.join(STORE_DIR), git: true, recovered: Vec::new() };
    let conflicts = recovery::apply(&store, &pending.join(".git/aster-recovery"), changes, ancestor, local, read)?;
    checkout.publish(root, true)?;
    Ok(conflicts)
}

fn ensure_dir(path: &Path) -> Result<(), Issue> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(()),
        Ok(_) => Err(Issue::StorePath),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn read(path: &Path) -> Result<Option<String>, Issue> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(Some(fs::read_to_string(path)?)),
        Ok(_) => Err(Issue::StorePath),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn atomic_write(path: &Path, text: &str) -> Result<(), Issue> {
    aster_platform::atomic_file::replace::<crate::Native>(path, text.as_bytes(), None, |temp| {
        crate::command_output::check()?;
        fs::rename(temp, path)
    }).map_err(Into::into)
}

impl Store {
    fn folder(folder: &Path) -> Result<Self, Issue> {
        if !folder.is_dir() { return Err(Issue::StorePath); }
        let root = folder.join(STORE_DIR);
        ensure_dir(&root)?;
        Ok(Self { root, git: false, recovered: Vec::new() })
    }

    fn git(config_dir: &Path, repository: &str) -> Result<Self, Issue> {
        let root = config_dir.join("sync-repo");
        ensure_dir(&root)?;
        let mut recovered = Vec::new();
        if !root.exists() {
            PendingCheckout::prepare(config_dir, repository)?.publish(&root, false)?;
        } else {
            let dot_git = root.join(".git");
            ensure_dir(&dot_git)?;
            if !dot_git.is_dir() { return Err(Issue::StorePath); }
            let origin = git_ok(&root, "config", ["config", "--get", "remote.origin.url"])?;
            if String::from_utf8_lossy(&origin.stdout).trim_end() != repository {
                PendingCheckout::prepare(config_dir, repository)?.publish(&root, true)?;
            } else {
                recovered = Self::refresh_checkout(config_dir, &root, repository)?;
            }
        }
        let store = root.join(STORE_DIR);
        ensure_dir(&store)?;
        Ok(Self { root: store, git: true, recovered })
    }

    fn refresh_checkout(dir: &Path, root: &Path, repository: &str) -> Result<Vec<String>, Issue> {
        if has_abandoned_lock(&root.join(".git"))? { return replace_locked_checkout(dir, root, repository); }
        finish_changes(root)?;
        let local = git_head(root, "HEAD")?;
        let upstream = git_head(root, "@{upstream}")?;
        if upstream.is_none() {
            let heads = git_ok(root, "ls-remote", ["ls-remote", "--heads", "origin"])?;
            if heads.stdout.is_empty() {
                if local.is_some() { git_ok(root, "push", ["push", "--set-upstream", "origin", "HEAD"])?; }
                return Ok(Vec::new());
            }
            let branch = git_ok(root, "branch", ["branch", "--show-current"])?;
            let branch = std::str::from_utf8(&branch.stdout).map_err(|_| Issue::Git("branch"))?.trim();
            let reference = format!("refs/heads/{branch}");
            if String::from_utf8_lossy(&heads.stdout).lines().any(|line| line.split_once('\t').is_some_and(|(_, name)| name == reference)) {
                git_ok(root, "config", ["config", "--local", &format!("branch.{branch}.remote"), "origin"])?;
                git_ok(root, "config", ["config", "--local", &format!("branch.{branch}.merge"), &reference])?;
            }
        }
        if git(root, "pull", ["pull", "--ff-only"])?.status.success() {
            let unpublished = match git_head(root, "@{upstream}")? {
                Some(_) => !git_ok(root, "rev-list", ["rev-list", "@{upstream}..HEAD"])?.stdout.is_empty(),
                None => true,
            };
            if unpublished {
                git_ok(root, "push", ["push", "--set-upstream", "origin", "HEAD"])?;
            }
            return Ok(Vec::new());
        }
        let local = local.ok_or(Issue::Git("pull"))?;
        let upstream = match git_head(root, "@{upstream}")? {
            Some(upstream) => upstream,
            None => {
                let branch = git_ok(root, "branch", ["branch", "--show-current"])?;
                let branch = String::from_utf8_lossy(&branch.stdout);
                git_head(root, &format!("refs/remotes/origin/{}", branch.trim()))?.ok_or(Issue::Git("pull"))?
            }
        };
        recover_checkout(dir, root, repository, &local, &upstream)
    }

    fn path(&self, name: &str) -> Result<PathBuf, Issue> {
        if !sync::valid_name(name) { return Err(Issue::Name); }
        ensure_dir(&self.root)?;
        let path = self.root.join(format!("{name}.toml"));
        if !self.git || !self.root.is_dir() { return Ok(path); }
        let root = self.root.parent().ok_or(Issue::StorePath)?;
        if !cfg!(windows) && !git(root, "config", ["config", "--type=bool", "--get", "core.ignorecase"])?.stdout.starts_with(b"true") {
            return Ok(path);
        }
        let tracked = git_ok(root, "ls-files", ["ls-files", "-z", "--", STORE_DIR])?;
        let files = std::str::from_utf8(&tracked.stdout).map_err(|_| Issue::Git("ls-files"))?;
        let folded = name.to_lowercase();
        let mut matches = files.split_terminator('\0').filter_map(snapshot_name).filter(|key| key.to_lowercase() == folded);
        let Some(key) = matches.next() else { return Ok(path) };
        if matches.next().is_some() { return Err(Issue::StoreChanged); }
        Ok(self.root.join(format!("{key}.toml")))
    }

    fn list(&self) -> Result<Vec<Entry>, Issue> {
        ensure_dir(&self.root)?;
        let dir = match fs::read_dir(&self.root) {
            Ok(dir) => dir,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut entries = Vec::new();
        for entry in dir {
            let entry = entry?;
            if !entry.file_type()?.is_file() { continue; }
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("toml") { continue; }
            let Some(name) = path.file_stem().and_then(|value| value.to_str()).filter(|name| sync::valid_name(name)) else { continue };
            let modified = entry.metadata()?.modified().map_or(0, seconds);
            let metadata = read(&path)?.and_then(|text| sync::metadata(&text).ok());
            let (machine, modified) = metadata.map_or_else(|| (String::new(), modified), |info| {
                (info.machine, if self.git { info.saved } else { modified })
            });
            entries.push(Entry { name: name.into(), machine, modified });
        }
        entries.sort_unstable_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.name.cmp(&b.name)));
        Ok(entries)
    }

    fn read(&self, name: &str) -> Result<Option<String>, Issue> {
        read(&self.path(name)?)
    }

    fn write(&self, name: &str, text: &str, new: bool, machine: &str) -> Result<(), Issue> {
        self.write_snapshot(name, text, new, machine, None)
    }

    fn lock_mutation(&self) -> Result<Option<fs::File>, Issue> {
        if self.git { return Ok(None); }
        lock_file(&self.root.parent().ok_or(Issue::StorePath)?.join(".aster-sync.lock")).map(Some)
    }

    fn write_snapshot(&self, name: &str, text: &str, new: bool, machine: &str, expected: Option<Option<&str>>) -> Result<(), Issue> {
        let _lock = self.lock_mutation()?;
        let path = self.path(name)?;
        let existing = read(&path)?;
        if expected.is_some_and(|expected| existing.as_deref() != expected) { return Err(Issue::StoreChanged); }
        if new && (existing.is_some() || self.list()?.iter().any(|entry| entry.name.eq_ignore_ascii_case(name))) {
            return Err(Issue::Exists);
        }
        crate::command_output::check().map_err(|_| Issue::Changed)?;
        if existing.as_deref() == Some(text) { return Ok(()); }
        if self.git { return self.publish(&path, Some(text), machine); }
        fs::create_dir_all(&self.root)?;
        atomic_write(&path, text)
    }

    fn delete(&self, name: &str, machine: &str) -> Result<(), Issue> {
        let _lock = self.lock_mutation()?;
        let path = self.path(name)?;
        read(&path)?.ok_or(Issue::Missing)?;
        crate::command_output::check().map_err(|_| Issue::Changed)?;
        if self.git { return self.publish(&path, None, machine); }
        fs::remove_file(path).map_err(Into::into)
    }

    fn publish(&self, path: &Path, text: Option<&str>, machine: &str) -> Result<(), Issue> {
        let name = path.file_stem().and_then(|v| v.to_str()).ok_or(Issue::Name)?;
        let root = self.root.parent().ok_or(Issue::StorePath)?;
        let staging = root.join(".git").join("aster-offer");
        if staging.try_exists()? { fs::remove_dir_all(&staging)?; }
        let published = push_aside(root, &staging, &format!("{STORE_DIR}/{name}.toml"), text, &format!("{machine}: {name}"));
        if let Err(error) = fs::remove_dir_all(&staging) {
            if error.kind() != io::ErrorKind::NotFound { tracing::warn!("sync staging folder: {error}"); }
        }
        published
    }
}

#[cfg(test)]
#[path = "../test/sync.rs"]
mod tests;
