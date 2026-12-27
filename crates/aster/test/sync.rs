use super::*;
use crate::prerequisite::prerequisite;
use std::process::{Command, Stdio};

#[path = "sync_model.rs"]
mod model;

pub(super) struct TempDir(pub(super) PathBuf);

impl TempDir {
    pub(super) fn new() -> Self { Self::at(unix_nanos()) }

    fn at(stamp: u128) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir();
        fs::create_dir_all(&root).unwrap();
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!("sync-test-{}-{stamp}-{id}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn folder_lists_reads_replaces_and_deletes_snapshots() {
    let dir = TempDir::new();
    let store = Store::folder(&dir.0).unwrap();
    let first = sync::extract_at("", &[], "desk", 10).unwrap();
    let second = sync::extract_at("", &[], "travel", 11).unwrap();
    assert!(store.list().unwrap().is_empty());
    store.write("Shared settings", &first, true, "desk").unwrap();
    assert!(store.write("Shared settings", &second, true, "travel").is_err());
    assert_eq!(store.read("Shared settings").unwrap(), Some(first));
    store.write("Shared settings", &second, false, "travel").unwrap();
    let entries = store.list().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "Shared settings");
    assert_eq!(entries[0].machine, "travel");
    assert!(entries[0].modified > 0);
    assert_eq!(store.read("Shared settings").unwrap(), Some(second));
    assert_eq!(fs::read_dir(dir.0.join("aster-sync")).unwrap().count(), 1);
    store.delete("Shared settings", "desk").unwrap();
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn folder_rejects_names_that_escape_or_alias_the_store() {
    let dir = TempDir::new();
    let store = Store::folder(&dir.0).unwrap();
    for name in ["", ".", "../outside", "nested/file", r"..\outside", "NUL", "COM1.port", "tail.", "a:b"] {
        assert!(store.read(name).is_err(), "{name}");
        assert!(store.write(name, "", false, "desk").is_err(), "{name}");
        assert!(store.delete(name, "desk").is_err(), "{name}");
    }
    assert!(!dir.0.join("outside.toml").exists());
}

#[test]
fn folder_rejects_an_automatic_write_based_on_an_old_snapshot() {
    let dir = TempDir::new();
    let store = Store::folder(&dir.0).unwrap();
    let original = sync::extract_at("", &[], "first", 10).unwrap();
    store.write("Shared", &original, true, "first").unwrap();
    let updated = sync::extract_at("", &[], "second", 12).unwrap();
    store.write("Shared", &updated, false, "second").unwrap();
    assert!(matches!(store.write_snapshot("Shared", &original, false, "first", Some(Some(&original))), Err(Issue::StoreChanged)));
    assert_eq!(store.read("Shared").unwrap(), Some(updated));
}

#[test]
fn git_round_trip_keeps_the_store_layout() {
    let dir = TempDir::new();
    let remote = dir.0.join("remote");
    fs::create_dir(&remote).unwrap();
    let Some(probe) = prerequisite(Command::new("git").arg("--version").output().ok(), "git") else { return };
    assert!(probe.status.success());
    let init = git(&remote, "init", ["init", "--bare", "--initial-branch=main"]).unwrap();
    assert!(init.status.success());
    let repo = dir.0.join("config");
    fs::create_dir(&repo).unwrap();
    let store = Store::git(&repo, remote.to_str().unwrap()).unwrap();
    let checkout = store.root.parent().unwrap();
    git_ok(checkout, "config", ["config", "user.name", "Aster Test"]).unwrap();
    git_ok(checkout, "config", ["config", "user.email", "aster-test@example.invalid"]).unwrap();
    let text = sync::extract_at("", &[], "desk", 10).unwrap();
    store.write("Shared", &text, true, "desk").unwrap();
    let second = dir.0.join("second");
    fs::create_dir(&second).unwrap();
    let store = Store::git(&second, remote.to_str().unwrap()).unwrap();
    assert_eq!(store.read("Shared").unwrap(), Some(text));
}

#[test]
fn git_recovers_a_rejected_push_and_keeps_both_snapshots() {
    let dir = TempDir::new();
    let remote = dir.0.join("remote");
    let first = dir.0.join("first");
    let second = dir.0.join("second");
    for path in [&remote, &first, &second] { fs::create_dir(path).unwrap(); }
    if prerequisite(Command::new("git").arg("--version").output().ok(), "git").is_none() { return; }
    git_ok(&remote, "init", ["init", "--bare", "--initial-branch=main"]).unwrap();
    let repository = remote.to_str().unwrap();
    let identity = |store: &Store| {
        let checkout = store.root.parent().unwrap();
        git_ok(checkout, "config", ["config", "user.name", "Aster Test"]).unwrap();
        git_ok(checkout, "config", ["config", "user.email", "aster-test@example.invalid"]).unwrap();
    };
    let a = Store::git(&first, repository).unwrap();
    identity(&a);
    let original = sync::extract_at("", &[], "first", 10).unwrap();
    a.write("Shared", &original, true, "first").unwrap();
    let b = Store::git(&second, repository).unwrap();
    identity(&b);
    let winner = sync::extract_at("", &[], "first", 11).unwrap();
    a.write("Shared", &winner, false, "first").unwrap();
    let loser = sync::extract_at("", &[], "second", 12).unwrap();
    assert_eq!(b.write("Shared", &loser, false, "second"), Err(Issue::StoreChanged));
    commit_like_the_previous_version(&b, "Shared", Some(&loser));
    let b = Store::git(&second, repository).unwrap();
    assert_eq!(b.read("Shared").unwrap(), Some(winner));
    let conflict = b.list().unwrap().into_iter().find(|entry| entry.name.starts_with("Shared (conflict ")).unwrap();
    assert_eq!(b.read(&conflict.name).unwrap(), Some(loser));
}

#[test]
fn inactive_address_change_keeps_content_baseline() {
    for backend in [Backend::Folder, Backend::Git] {
        let mut prefs = Preferences { backend, folder: "store".into(), repository: "repo".into(), ..Default::default() };
        let original = prefs.clone();
        let target = baseline_target(&prefs, "Shared");
        let encode = |target| serde_json::to_string(&Baseline { target, local: 1, remote: Some(2), saved: None, sections: Some(Default::default()), place: None, known: Default::default(), refused: false }).unwrap();
        let legacy = encode(fingerprint((backend, "store", "repo", "Shared", &prefs.parts)));
        assert!(matching_baseline(&legacy, &prefs, "Shared", target).is_some());
        if backend == Backend::Folder { prefs.repository.clear(); } else { prefs.folder.clear(); }
        assert!(prefs.same_target(&original));
        assert_eq!(baseline_target(&prefs, "Shared"), target);
        assert!(matching_baseline(&encode(target), &prefs, "Shared", target).is_some());
        assert!(matching_baseline(&legacy, &prefs, "Shared", target).is_none());
        if backend == Backend::Folder { prefs.folder.push(' '); } else { prefs.repository.push(' '); }
        assert!(!prefs.same_target(&original));
        assert_eq!(baseline_target(&prefs, "Shared"), target);
    }
}

#[test]
fn unknown_baseline_never_overwrites_older_remote_snapshot() {
    use aster_core::config::Config;
    use aster_core::sync::Part;
    for invalid in [false, true] {
        let dir = TempDir::new();
        let path = dir.0.join("config.toml");
        let store = Store::folder(&dir.0).unwrap();
        let access = Mutex::new(crate::config_file::ConfigAccess::default());
        let mut config = Config::default();
        config.appearance.opacity = 0.6;
        config.sync = Preferences { backend: Backend::Folder, folder: dir.0.to_string_lossy().into_owned(), name: "Shared".into(),
            automatic: true, parts: vec![Part::Appearance], ..Default::default() };
        fs::write(&path, config.to_text()).unwrap();
        let remote = sync::extract_at("[appearance]\nopacity = 0.8\n", &[Part::Appearance], "Laptop", 10).unwrap();
        store.write("Shared", &remote, true, "Laptop").unwrap();
        let target = baseline_target(&config.sync, "Shared") ^ 1;
        let state = serde_json::to_string(&Baseline { target, local: 1, remote: None, saved: None, sections: Some(Default::default()), place: None, known: Default::default(), refused: false }).unwrap();
        fs::write(dir.0.join("sync-state.json"), if invalid { "{" } else { &state }).unwrap();
        let report = perform(&path, &access, "Desk", &config.sync, Operation::Automatic).unwrap();
        assert!(report.applied && report.conflict.is_some());
        assert_eq!(store.read("Shared").unwrap(), Some(remote));
    }
}

#[test]
fn automatic_folder_conflict_preserves_local_and_applies_remote() {
    use aster_core::config::Config;
    use aster_core::sync::Part;
    let dir = TempDir::new();
    let store = Store::folder(&dir.0).unwrap();
    let path = dir.0.join("config.toml");
    let access = Mutex::new(crate::config_file::ConfigAccess::default());
    let preferences = Preferences {
        backend: Backend::Folder, folder: dir.0.to_string_lossy().into_owned(), name: "Shared".into(),
        parts: vec![Part::Appearance], automatic: true, ..Default::default()
    };
    let mut config = Config { sync: preferences, ..Default::default() };
    config.appearance.opacity = 0.5;
    fs::write(&path, config.to_text()).unwrap();
    perform(&path, &access, "Desk", &config.sync, Operation::Automatic).unwrap();

    let text = fs::read_to_string(&path).unwrap();
    let mut changed = Config::parse(&text).unwrap();
    changed.appearance.opacity = 0.6;
    fs::write(&path, changed.to_text()).unwrap();
    let remote = sync::extract_at("[appearance]\nopacity = 0.8\n", &[Part::Appearance], "Laptop", 10).unwrap();
    store.write("Shared", &remote, false, "Laptop").unwrap();
    let report = perform(&path, &access, "Desk", &changed.sync, Operation::Automatic).unwrap();
    let conflict = report.conflict.unwrap();
    assert!(conflict.starts_with("Shared (conflict "));
    let saved = store.read(&conflict).unwrap().unwrap();
    assert_eq!(Config::parse(&sync::merge("", &saved, &[Part::Appearance]).unwrap()).unwrap().appearance.opacity, 0.6);
    assert_eq!(store.read("Shared").unwrap(), Some(remote));
    assert_eq!(Config::parse(&fs::read_to_string(&path).unwrap()).unwrap().appearance.opacity, 0.8);
    let next = perform(&path, &access, "Desk", &changed.sync, Operation::Automatic).unwrap();
    assert!(next.conflict.is_none());
    assert!(next.saved.is_none());
}

fn automatic_folder(dir: &TempDir) -> aster_core::config::Config {
    let mut config = aster_core::config::Config { sync: Preferences {
        backend: Backend::Folder, folder: dir.0.to_string_lossy().into_owned(), name: "Shared".into(),
        parts: vec![aster_core::sync::Part::Appearance], automatic: true, ..Default::default()
    }, ..Default::default() };
    config.appearance.opacity = 0.5;
    fs::write(dir.0.join("config.toml"), config.to_text()).unwrap();
    config
}

#[test]
fn a_snapshot_written_by_another_machine_during_an_upload_is_not_replaced() {
    let dir = TempDir::new();
    let config = automatic_folder(&dir);
    automatic_pass(&dir.0, &config.sync).unwrap();
    set_local_opacity(&dir.0, 0.6);
    let laptop = sync::extract_at("[appearance]\nopacity = 0.8\n", &config.sync.parts, "Laptop", 10).unwrap();
    let (sending, shared, text) = (dir.0.join("sync-pending.json"), dir.0.join("aster-sync/Shared.toml"), laptop.clone());
    let written = std::cell::Cell::new(false);
    let other_machine_writes = move || {
        if sending.exists() && !written.replace(true) { fs::write(&shared, &text).unwrap(); }
        false
    };
    let result = crate::command_output::within(Duration::from_secs(30), other_machine_writes, || automatic_pass(&dir.0, &config.sync));
    assert!(matches!(result, Err(Issue::StoreChanged)));
    assert_eq!(Store::folder(&dir.0).unwrap().read("Shared").unwrap(), Some(laptop));
    let next = automatic_pass(&dir.0, &config.sync).unwrap();
    assert!(next.applied && next.conflict.is_some());
}

#[test]
fn a_download_cancelled_before_it_is_saved_leaves_the_settings_alone() {
    let dir = TempDir::new();
    let config = automatic_folder(&dir);
    let laptop = sync::extract_at("[appearance]\nopacity = 0.8\n", &config.sync.parts, "Laptop", 10).unwrap();
    Store::folder(&dir.0).unwrap().write("Shared", &laptop, true, "Laptop").unwrap();
    let access = Mutex::new(crate::config_file::ConfigAccess::default());
    let download = || perform(&dir.0.join("config.toml"), &access, "Desk", &config.sync, Operation::Download("Shared".into()));
    let checks = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = |allowed: usize| { let checks = checks.clone(); move || { checks.set(checks.get() + 1); checks.get() > allowed } };
    crate::command_output::within(Duration::from_secs(30), counted(usize::MAX), || crate::config_file::with_access(&access, |guard| guard.load_sync(&dir.0.join("config.toml")))).unwrap();
    let loading = checks.replace(0);
    let result = crate::command_output::within(Duration::from_secs(30), counted(loading), download);
    assert_eq!(result.err(), Some(Issue::Changed));
    assert_eq!(local_opacity(&dir.0), 0.5);
    download().unwrap();
    assert_eq!(local_opacity(&dir.0), 0.8);
}

#[test]
fn an_upload_leaves_the_settings_file_alone_and_its_time_outlives_a_restart() {
    use aster_core::config::Config;
    use aster_core::sync::Part;
    let dir = TempDir::new();
    let path = dir.0.join("config.toml");
    let mut config = Config { sync: Preferences {
        backend: Backend::Folder, folder: dir.0.to_string_lossy().into_owned(), name: "Shared".into(),
        parts: vec![Part::Appearance], automatic: true, ..Default::default()
    }, ..Default::default() };
    config.appearance.opacity = 0.5;
    let text = config.to_text();
    fs::write(&path, &text).unwrap();
    let run = |operation| perform(&path, &Mutex::new(crate::config_file::ConfigAccess::default()), "Desk", &config.sync, operation).unwrap();
    assert_eq!(run(Operation::List).synced, None);
    let uploaded = run(Operation::Automatic);
    assert!(uploaded.saved.is_some());
    assert_eq!(uploaded.synced, uploaded.saved);
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    for operation in [Operation::List, Operation::Automatic] {
        let next = run(operation);
        assert_eq!((next.saved, next.synced), (None, uploaded.saved));
    }
}

#[test]
fn settings_without_a_sync_record_never_replace_an_older_remote_snapshot() {
    use aster_core::config::Config;
    use aster_core::sync::Part;
    let dir = TempDir::new();
    let path = dir.0.join("config.toml");
    let store = Store::folder(&dir.0).unwrap();
    let access = Mutex::new(crate::config_file::ConfigAccess::default());
    let mut config = Config { sync: Preferences {
        backend: Backend::Folder, folder: dir.0.to_string_lossy().into_owned(), name: "Shared".into(),
        parts: vec![Part::Appearance], automatic: true, ..Default::default()
    }, ..Default::default() };
    config.appearance.opacity = 0.6;
    let text = config.to_text();
    assert!(text.contains("[sync]\n"));
    fs::write(&path, text.replace("[sync]\n", "[sync]\nlast-synced = 20\n")).unwrap();
    let remote = sync::extract_at("[appearance]\nopacity = 0.8\n", &[Part::Appearance], "Laptop", 10).unwrap();
    store.write("Shared", &remote, true, "Laptop").unwrap();
    let report = perform(&path, &access, "Desk", &config.sync, Operation::Automatic).unwrap();
    assert!(report.applied && report.conflict.is_some());
    assert_eq!(store.read("Shared").unwrap(), Some(remote));
}

#[test]
fn automatic_upload_includes_local_changes_outside_the_remote_parts() {
    use aster_core::config::Config;
    use aster_core::sync::Part;
    let dir = TempDir::new();
    let path = dir.0.join("config.toml");
    let store = Store::folder(&dir.0).unwrap();
    let access = Mutex::new(crate::config_file::ConfigAccess::default());
    let mut config = Config { sync: Preferences {
        backend: Backend::Folder, folder: dir.0.to_string_lossy().into_owned(), name: "Shared".into(),
        parts: vec![Part::Appearance, Part::Terminal], automatic: true, ..Default::default()
    }, ..Default::default() };
    fs::write(&path, config.to_text()).unwrap();
    let remote = sync::extract_at("", &[Part::Appearance], "Laptop", 10).unwrap();
    store.write("Shared", &remote, true, "Laptop").unwrap();
    perform(&path, &access, "Desk", &config.sync, Operation::Automatic).unwrap();
    config = Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    config.terminal.scrollback_lines = 535;
    fs::write(&path, config.to_text()).unwrap();
    perform(&path, &access, "Desk", &config.sync, Operation::Automatic).unwrap();
    let snapshot = store.read("Shared").unwrap().unwrap();
    let merged = sync::merge("", &snapshot, &[Part::Terminal]).unwrap();
    assert_eq!(Config::parse(&merged).unwrap().terminal.scrollback_lines, 535);
}

#[test]
fn saving_an_edit_keeps_settings_downloaded_since_the_edit_started() {
    use aster_core::config::Config;
    use aster_core::sync::Part;
    let dir = TempDir::new();
    let store = Store::folder(&dir.0).unwrap();
    let path = dir.0.join("config.toml");
    let access = Mutex::new(crate::config_file::ConfigAccess::default());
    let base = Config { sync: Preferences {
        backend: Backend::Folder, folder: dir.0.to_string_lossy().into_owned(),
        name: "Shared".into(), parts: vec![Part::Appearance], ..Default::default()
    }, ..Default::default() };
    fs::write(&path, base.to_text()).unwrap();
    let remote = sync::extract_at("[appearance]\nopacity = 0.8\n", &[Part::Appearance], "Laptop", 10).unwrap();
    store.write("Shared", &remote, false, "Laptop").unwrap();
    let mut editing = base.clone();
    editing.terminal.scrollback_lines = 1200;
    perform(&path, &access, "Desk", &base.sync, Operation::Download("Shared".into())).unwrap();
    access.lock().unwrap().save_settings(&path, &mut editing, "", Some(&base)).unwrap();
    let saved = Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved.appearance.opacity, 0.8);
    assert_eq!(saved.terminal.scrollback_lines, 1200);
}

#[test]
fn sync_fixtures_with_identical_timestamps_are_distinct() {
    let first = TempDir::at(1);
    let second = TempDir::at(1);
    assert_ne!(first.0, second.0);
    drop(first);
    assert!(second.0.is_dir());
}

#[test]
fn sync_stalled_backend_releases_request() {
    let dir = crate::test_dir::TestDir::new("stall");
    let (input, _hold) = io::pipe().unwrap();
    let (notify, ready) = std::sync::mpsc::channel();
    let gate = std::cell::Cell::new(Some((input, notify)));
    let (send, received) = crossbeam_channel::unbounded();
    let worker = Worker::start::<crate::Native>(Some(dir.join("config.toml")), Arc::default(), move |event| {
        if let Event::Machine(_) = event {
            let (input, notify) = gate.take().unwrap();
            crate::command_output::arm(input, notify);
        }
        if let Event::Finished(result) = event { send.send(result.is_ok()).unwrap(); }
    }).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let source = Preferences { backend: Backend::Git, repository: "fixture".into(), ..Default::default() };
    assert!(worker.request(source, Operation::List, cancel.clone()));
    let limit = Duration::from_secs(10);
    ready.recv_timeout(limit).unwrap();
    cancel.store(true, Ordering::Release);
    assert!(!received.recv_timeout(limit).unwrap());
    let source = Preferences { backend: Backend::Folder, folder: dir.to_string_lossy().into_owned(), ..Default::default() };
    assert!(worker.request(source, Operation::List, Arc::default()));
    assert!(received.recv_timeout(limit).unwrap());
}

thread_local! {
    pub static INTERRUPT_CLONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn cancelled_initial_checkout_leaves_store_retryable() {
    let dir = crate::test_dir::TestDir::new("clone");
    INTERRUPT_CLONE.set(true);
    assert!(matches!(Store::git(&dir, "unused"), Err(Issue::Changed)));
    assert_eq!(fs::read_dir(&*dir).unwrap().count(), 0);
    let remote = std::env::temp_dir().join(dir.file_name().unwrap()).join("origin");
    fs::create_dir(&remote).unwrap();
    git_ok(&remote, "init", ["init", "--bare"]).unwrap();
    Store::git(&dir, remote.to_str().unwrap()).unwrap();
    INTERRUPT_CLONE.set(true);
    assert!(matches!(Store::git(&dir, "unused"), Err(Issue::Changed)));
    assert!(dir.join("sync-repo/.git").is_dir());
    assert_eq!(fs::read_dir(&*dir).unwrap().count(), 2);
}

#[test]
fn cancel_sync_waiting_for_folder_lock_releases_worker() {
    let dir = crate::test_dir::TestDir::new("sync-lock");
    let other = crate::test_dir::TestDir::new("sync-next");
    let store = Store::folder(&dir).unwrap();
    let held = store.lock_mutation().unwrap();
    let (wake, wait) = crossbeam_channel::bounded(1);
    let (done, result) = crossbeam_channel::bounded(1);
    let next = other.to_path_buf();
    let thread = std::thread::spawn(move || {
        let polls = std::cell::Cell::new(0);
        let cancelled = crate::command_output::within(Duration::from_secs(30), move || {
            let count = polls.get();
            polls.set(count+1);
            if count == 1 { wake.send(()).unwrap(); }
            count > 0
        }, || store.lock_mutation());
        let next = Store::folder(&next).unwrap().lock_mutation();
        done.send((matches!(cancelled, Err(Issue::Changed)), next.is_ok())).unwrap();
    });
    let polled = wait.recv_timeout(Duration::from_secs(3)).is_ok();
    let outcome = polled.then(|| result.recv_timeout(Duration::from_secs(3)).unwrap());
    drop(held);
    thread.join().unwrap();
    assert_eq!(outcome, Some((true, true)));
}

fn git_fixture() -> Option<(TempDir, PathBuf, PathBuf)> {
    let dir = TempDir::new();
    let (remote, home) = (dir.0.join("remote"), dir.0.join("home"));
    for path in [&remote, &home] { fs::create_dir(path).unwrap(); }
    let created = git_ok(&remote, "init", ["init", "--bare", "--initial-branch=main"]);
    prerequisite((!matches!(created, Err(Issue::GitMissing))).then_some(()), "git")?;
    created.unwrap();
    add_config(&remote, "[receive]\n\tautogc = false");
    Some((dir, remote, home))
}

fn add_config(repository: &Path, lines: &str) {
    use std::io::Write;
    writeln!(fs::File::options().append(true).open(repository.join("config")).unwrap(), "{lines}").unwrap();
}

fn set_identity(store: &Store, name: &str) {
    add_config(&store.root.with_file_name(".git"), &format!("[user]\n\tname = \"{name}\"\n\temail = aster-test@example.invalid\n[maintenance]\n\tauto = false"));
}

fn send_together(store: &Store, snapshots: &[(&str, String)]) {
    fs::create_dir_all(&store.root).unwrap();
    for (name, text) in snapshots { fs::write(store.root.join(format!("{name}.toml")), text).unwrap(); }
    let checkout = store.root.parent().unwrap();
    record(checkout, STORE_DIR, "first snapshots").unwrap();
    git_ok(checkout, "push", ["push", "--set-upstream", "origin", "HEAD"]).unwrap();
}

fn commit_like_the_previous_version(store: &Store, name: &str, text: Option<&str>) {
    let path = store.root.join(format!("{name}.toml"));
    if let Some(text) = text { fs::write(path, text).unwrap(); } else { fs::remove_file(path).unwrap(); }
    record(store.root.parent().unwrap(), &format!(":(literal){STORE_DIR}/{name}.toml"), name).unwrap();
}

fn commit_the_refused_snapshot(home: &Path) {
    let root = home.join("sync-repo");
    let lost = String::from_utf8(git_ok(&root, "fsck", ["fsck", "--no-reflogs"]).unwrap().stdout).unwrap();
    let commits: Vec<_> = lost.lines().filter_map(|line| line.strip_prefix("dangling commit ")).collect();
    assert_eq!(commits.len(), 1, "{lost}");
    git_ok(&root, "merge", ["merge", "--ff-only", commits[0]]).unwrap();
}

fn other_machine(dir: &TempDir, repository: &str) -> Store {
    let other = dir.0.join("other");
    let new = !other.exists();
    if new { fs::create_dir(&other).unwrap(); }
    let store = Store::git(&other, repository).unwrap();
    if new { set_identity(&store, "Aster Test"); }
    store
}

fn automatic_git(home: &Path, repository: &str, opacity: f32) -> aster_core::config::Config {
    use aster_core::{config::Config, sync::Part};
    let mut config = Config { sync: Preferences {
        backend: Backend::Git, repository: repository.into(), name: "Shared".into(),
        parts: vec![Part::Appearance], automatic: true, ..Default::default()
    }, ..Default::default() };
    config.appearance.opacity = opacity;
    fs::write(home.join("config.toml"), config.to_text()).unwrap();
    config
}

fn automatic_pass(home: &Path, preferences: &Preferences) -> Result<Report, Issue> {
    let access = Mutex::new(crate::config_file::ConfigAccess::default());
    perform(&home.join("config.toml"), &access, "Desk", preferences, Operation::Automatic)
}

fn opacity(text: &str) -> f32 {
    use aster_core::{config::Config, sync::Part};
    Config::parse(&sync::merge("", text, &[Part::Appearance]).unwrap()).unwrap().appearance.opacity
}

#[test]
fn git_checkout_line_endings_do_not_turn_consecutive_edits_into_conflicts() {
    let Some((_dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    let store = Store::git(&home, repository).unwrap();
    set_identity(&store, "Desk");
    let root = store.root.parent().unwrap();
    fs::write(root.join(".gitattributes"), "* text eol=crlf\n").unwrap();
    record(root, ".gitattributes", "Use CRLF in the checkout").unwrap();
    git_ok(root, "push", ["push", "--set-upstream", "origin", "HEAD"]).unwrap();
    for value in [0.4, 0.5, 0.6, 0.7] {
        let config = automatic_git(&home, repository, value);
        let result = automatic_pass(&home, &config.sync).unwrap();
        assert_eq!(result.conflict, None, "{value}");
        let snapshot = fs::read_to_string(store.root.join("Shared.toml")).unwrap();
        assert!(snapshot.contains("\r\n"));
        assert_eq!(opacity(&snapshot), value);
        assert_eq!(store.list().unwrap().len(), 1);
        if value == 0.5 {
            fs::rename(home.join("sync-state.json"), home.join("sync-pending.json")).unwrap();
        }
    }
    assert!(!home.join("sync-pending.json").exists());
}

#[test]
fn git_writes_and_deletes_use_the_tracked_spelling_on_a_case_insensitive_checkout() {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    let snapshot = |n| sync::extract_at("", &[], "Desk", n).unwrap();
    other_machine(&dir, repository).write("Shared", &snapshot(0), true, "Laptop").unwrap();
    let store = Store::git(&home, repository).unwrap();
    set_identity(&store, "Desk");
    let root = store.root.parent().unwrap();
    git_ok(root, "config", ["config", "core.ignorecase", "true"]).unwrap();
    for n in [1, 3] {
        let local = Store::git(&home, repository).unwrap();
        assert_eq!(local.read("shared").unwrap(), Some(snapshot(n - 1)));
        local.write("shared", &snapshot(n), false, "Desk").unwrap();
        assert_eq!(snapshot_files(root, "HEAD").unwrap(), BTreeSet::from(["aster-sync/Shared.toml".into()]));
        assert!(git_ok(root, "status", ["status", "--porcelain"]).unwrap().stdout.is_empty());
        let peer = other_machine(&dir, repository);
        assert_eq!(peer.read("Shared").unwrap(), Some(snapshot(n)));
        peer.write("Shared", &snapshot(n + 1), false, "Laptop").unwrap();
    }
    Store::git(&home, repository).unwrap().delete("shared", "Desk").unwrap();
    assert!(snapshot_files(root, "HEAD").unwrap().is_empty());
    assert!(other_machine(&dir, repository).read("Shared").unwrap().is_none());
}

#[test]
fn git_recovers_the_upstream_after_an_interrupted_first_publication() {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    let store = Store::git(&home, repository).unwrap();
    set_identity(&store, "Desk");
    let root = store.root.parent().unwrap();
    let empty = other_machine(&dir, repository);
    let unborn = empty.root.parent().unwrap();
    let text = sync::extract_at("", &[], "Desk", 1).unwrap();
    store.write("Shared", &text, true, "Desk").unwrap();
    for checkout in [root, unborn] {
        git_ok(checkout, "config", ["config", "--remove-section", "branch.main"]).unwrap();
        let next = Store::git(checkout.parent().unwrap(), repository).unwrap();
        assert_eq!(next.read("Shared").unwrap().as_deref(), Some(text.as_str()));
        assert_eq!(git_head(checkout, "@{upstream}").unwrap(), git_head(checkout, "HEAD").unwrap());
    }
}

#[test]
fn failed_commit_is_not_reported_as_synced() {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    set_identity(&Store::git(&home, repository).unwrap(), "");
    let config = automatic_git(&home, repository, 0.5);
    for _ in 0..3 {
        assert!(matches!(automatic_pass(&home, &config.sync), Err(Issue::Git("commit"))));
        assert!(!home.join("sync-state.json").exists());
        assert!(!home.join("sync-repo/aster-sync/Shared.toml").exists());
    }
    set_identity(&Store::git(&home, repository).unwrap(), "Aster Test");
    assert!(automatic_pass(&home, &config.sync).unwrap().saved.is_some());
    assert_eq!(opacity(&other_machine(&dir, repository).read("Shared").unwrap().unwrap()), 0.5);
}

#[test]
fn failed_push_is_not_reported_as_synced_until_it_is_delivered() {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    set_identity(&Store::git(&home, repository).unwrap(), "Aster Test");
    let config = automatic_git(&home, repository, 0.5);
    let objects = remote.join("objects");
    fs::rename(&objects, remote.join("offline")).unwrap();
    for _ in 0..2 {
        assert!(matches!(automatic_pass(&home, &config.sync), Err(Issue::Git(_))));
        assert!(!home.join("sync-state.json").exists());
    }
    fs::rename(remote.join("offline"), objects).unwrap();
    automatic_pass(&home, &config.sync).unwrap();
    assert_eq!(opacity(&other_machine(&dir, repository).read("Shared").unwrap().unwrap()), 0.5);
}

#[test]
fn rejected_push_stays_an_error_and_the_commit_is_sent_later() {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    set_identity(&Store::git(&home, repository).unwrap(), "Aster Test");
    let config = automatic_git(&home, repository, 0.5);
    git_ok(&remote, "config", ["--git-dir=.", "config", "receive.maxInputSize", "1"]).unwrap();
    for _ in 0..3 {
        assert!(matches!(automatic_pass(&home, &config.sync), Err(Issue::Git("push"))));
        assert!(!home.join("sync-state.json").exists());
    }
    git_ok(&remote, "config", ["--git-dir=.", "config", "--unset", "receive.maxInputSize"]).unwrap();
    assert!(automatic_pass(&home, &config.sync).unwrap().saved.is_some());
    assert_eq!(opacity(&other_machine(&dir, repository).read("Shared").unwrap().unwrap()), 0.5);
}

#[test]
fn snapshot_left_uncommitted_by_a_restart_is_published() {
    for staged in [false, true] {
        let Some((dir, remote, home)) = git_fixture() else { return };
        let repository = remote.to_str().unwrap();
        let store = Store::git(&home, repository).unwrap();
        set_identity(&store, "Aster Test");
        let text = sync::extract_at("", &[], "home", 1).unwrap();
        fs::create_dir_all(&store.root).unwrap();
        fs::write(store.root.join("Shared.toml"), &text).unwrap();
        fs::write(store.root.join("Shared.1.2.3.tmp"), "partial").unwrap();
        if staged { git_ok(&home.join("sync-repo"), "add", ["add", "aster-sync/Shared.toml"]).unwrap(); }
        assert_eq!(Store::git(&home, repository).unwrap().read("Shared").unwrap(), Some(text.clone()));
        let other = other_machine(&dir, repository);
        assert_eq!(other.read("Shared").unwrap(), Some(text));
        assert!(!other.root.join("Shared.1.2.3.tmp").exists());
    }
}

#[test]
fn installation_with_an_uncommitted_snapshot_keeps_both_sides() {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    let store = Store::git(&home, repository).unwrap();
    set_identity(&store, "Aster Test");
    let config = automatic_git(&home, repository, 0.5);
    automatic_pass(&home, &config.sync).unwrap();
    set_identity(&store, "");
    let local = sync::extract_at("[appearance]\nopacity = 0.6\n", &config.sync.parts, "Desk", 5).unwrap();
    let copy = sync::extract_at("[appearance]\nopacity = 0.7\n", &config.sync.parts, "Desk", 6).unwrap();
    fs::write(store.root.join("Shared.toml"), &local).unwrap();
    fs::write(store.root.join("Shared (conflict 1).toml"), &copy).unwrap();
    let remote_text = sync::extract_at("[appearance]\nopacity = 0.8\n", &config.sync.parts, "Laptop", 7).unwrap();
    let other = other_machine(&dir, repository);
    other.write("Shared", &remote_text, false, "Laptop").unwrap();
    for _ in 0..2 { assert!(matches!(Store::git(&home, repository), Err(Issue::Git("commit")))); }
    set_identity(&store, "Aster Test");
    let store = Store::git(&home, repository).unwrap();
    assert_eq!(store.read("Shared").unwrap(), Some(remote_text));
    let mut kept: Vec<_> = store.list().unwrap().into_iter().filter(|entry| entry.name != "Shared").map(|entry| store.read(&entry.name).unwrap().unwrap()).collect();
    kept.sort_by_key(|text| opacity(text).to_bits());
    assert_eq!(kept, [local, copy]);
    assert_eq!(other_machine(&dir, repository).list().unwrap().len(), 3);
}

#[test]
fn failed_delete_and_overwrite_put_the_snapshot_back() {
    let Some((_dir, remote, home)) = git_fixture() else { return };
    let store = Store::git(&home, remote.to_str().unwrap()).unwrap();
    set_identity(&store, "Aster Test");
    let original = sync::extract_at("", &[], "home", 1).unwrap();
    store.write("Shared", &original, true, "home").unwrap();
    set_identity(&store, "");
    assert!(matches!(store.delete("Shared", "home"), Err(Issue::Git("commit"))));
    assert_eq!(store.read("Shared").unwrap(), Some(original.clone()));
    let changed = sync::extract_at("", &[], "home", 2).unwrap();
    assert!(matches!(store.write("Shared", &changed, false, "home"), Err(Issue::Git("commit"))));
    assert_eq!(store.read("Shared").unwrap(), Some(original.clone()));
    assert_eq!(Store::git(&home, remote.to_str().unwrap()).unwrap().read("Shared").unwrap(), Some(original));
}

fn leave_lock(path: &Path, age: Duration) {
    fs::write(path, "").unwrap();
    fs::File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() - age).unwrap();
}

fn previous_checkouts(home: &Path) -> Vec<PathBuf> {
    fs::read_dir(home).unwrap().map(|entry| entry.unwrap().path())
        .filter(|path| path.file_name().unwrap().to_string_lossy().starts_with("sync-repo.previous.")).collect()
}

fn sync_continues_after_an_abandoned_lock(lock_name: &str) {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    let store = Store::git(&home, repository).unwrap();
    set_identity(&store, "Aster Test");
    let snapshot = |machine: &str, at| sync::extract_at("", &[], machine, at).unwrap();
    send_together(&store, &["Shared", "Gone", "Same", "Lost"].map(|name| (name, snapshot("home", 1))));
    reject_pushes(&remote, true);
    assert_eq!(store.write("Unsent", &snapshot("home", 2), true, "home"), Err(Issue::Git("push")));
    assert_eq!(store.delete("Gone", "home"), Err(Issue::Git("push")));
    reject_pushes(&remote, false);
    for name in ["Unsent", "Vanished"] { commit_like_the_previous_version(&store, name, Some(&snapshot("home", 2))); }
    commit_like_the_previous_version(&store, "Gone", None);
    fs::write(store.root.join("Shared.toml"), snapshot("home", 3)).unwrap();
    fs::write(store.root.join("Broken.toml"), "partial [").unwrap();
    for name in ["Lost", "Vanished"] { fs::remove_file(store.root.join(format!("{name}.toml"))).unwrap(); }
    other_machine(&dir, repository).write("Shared", &snapshot("other", 4), false, "other").unwrap();
    let lock = home.join("sync-repo/.git").join(lock_name);
    leave_lock(&lock, OPERATION_LIMIT + Duration::from_secs(1));
    let store = Store::git(&home, repository).unwrap();
    assert_eq!(store.read("Shared").unwrap(), Some(snapshot("other", 4)));
    assert_eq!(store.read("Unsent").unwrap(), Some(snapshot("home", 2)));
    assert_eq!(store.read("Same").unwrap(), Some(snapshot("home", 1)));
    assert_eq!((store.read("Gone").unwrap(), store.read("Broken").unwrap()), (None, None));
    assert_eq!((store.read("Lost").unwrap(), store.read("Vanished").unwrap()), (Some(snapshot("home", 1)), Some(snapshot("home", 2))));
    assert_eq!(store.read(&store.recovered[0]).unwrap(), Some(snapshot("home", 3)));
    let previous = previous_checkouts(&home);
    assert_eq!(previous.len(), 1);
    assert!(previous[0].join(".git").join(lock_name).exists());
    store.write("Shared", &snapshot("home", 5), false, "home").unwrap();
    let delivered = git_ok(&remote, "show", ["--git-dir=.", "show", "main:aster-sync/Shared.toml"]).unwrap();
    assert_eq!(String::from_utf8(delivered.stdout).unwrap(), snapshot("home", 5));
}

#[test]
fn abandoned_index_lock_does_not_disable_sync_or_lose_changes() { sync_continues_after_an_abandoned_lock("index.lock"); }

#[test]
fn abandoned_head_lock_does_not_disable_sync_or_lose_changes() { sync_continues_after_an_abandoned_lock("HEAD.lock"); }

#[test]
fn abandoned_branch_lock_does_not_disable_sync_or_lose_changes() { sync_continues_after_an_abandoned_lock("refs/heads/main.lock"); }

#[test]
fn recent_git_lock_is_left_to_its_owner() {
    let Some((_dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    let store = Store::git(&home, repository).unwrap();
    set_identity(&store, "Aster Test");
    let snapshot = |at| sync::extract_at("", &[], "home", at).unwrap();
    store.write("Shared", &snapshot(1), true, "home").unwrap();
    let lock = home.join("sync-repo/.git/index.lock");
    for age in [Duration::ZERO, OPERATION_LIMIT - Duration::from_secs(60)] {
        leave_lock(&lock, age);
        let store = Store::git(&home, repository).unwrap();
        assert!(matches!(store.write("Shared", &snapshot(2), false, "home"), Err(Issue::Git("add"))));
        assert_eq!(store.read("Shared").unwrap(), Some(snapshot(1)));
        assert!(lock.exists());
        assert!(previous_checkouts(&home).is_empty());
    }
    fs::remove_file(lock).unwrap();
    Store::git(&home, repository).unwrap().write("Shared", &snapshot(2), false, "home").unwrap();
}

fn reject_pushes(remote: &Path, reject: bool) {
    add_config(remote, if reject { "[receive]\n\tmaxInputSize = 1" } else { "[receive]\n\tmaxInputSize = 0" });
}

fn missing_snapshots_come_back(whole_folder: bool, staged: bool) {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    let store = Store::git(&home, repository).unwrap();
    set_identity(&store, "Aster Test");
    let snapshot = |machine: &str, at| sync::extract_at("", &[], machine, at).unwrap();
    send_together(&store, &["Desk", "[a] Laptop", "Shared"].map(|name| (name, snapshot(name, 1))));
    if whole_folder {
        fs::remove_dir_all(&store.root).unwrap();
    } else {
        fs::remove_file(store.root.join("[a] Laptop.toml")).unwrap();
        fs::write(store.root.join("Desk.toml"), snapshot("Desk", 2)).unwrap();
    }
    if staged { git_ok(&home.join("sync-repo"), "add", ["add", "-A"]).unwrap(); }
    let store = Store::git(&home, repository).unwrap();
    let other = other_machine(&dir, repository);
    for store in [&store, &other] {
        assert_eq!(store.read("[a] Laptop").unwrap(), Some(snapshot("[a] Laptop", 1)), "{whole_folder} {staged}");
        assert_eq!(store.read("Desk").unwrap(), Some(snapshot("Desk", if whole_folder { 1 } else { 2 })));
        assert_eq!(store.read("Shared").unwrap(), Some(snapshot("Shared", 1)));
    }
}

#[test]
fn a_snapshot_missing_from_the_checkout_is_restored_and_stays_in_the_repository() { missing_snapshots_come_back(false, false); }

#[test]
fn a_snapshot_whose_removal_was_staged_is_restored_and_stays_in_the_repository() { missing_snapshots_come_back(false, true); }

#[test]
fn a_missing_snapshot_folder_is_restored_and_stays_in_the_repository() { missing_snapshots_come_back(true, false); }

#[test]
fn a_snapshot_folder_whose_removal_was_staged_is_restored_and_stays_in_the_repository() { missing_snapshots_come_back(true, true); }

#[test]
fn a_deletion_of_the_last_snapshot_interrupted_before_its_commit_does_not_stop_sync() {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    let store = Store::git(&home, repository).unwrap();
    set_identity(&store, "Aster Test");
    let text = sync::extract_at("", &[], "home", 1).unwrap();
    store.write("Shared", &text, true, "home").unwrap();
    fs::remove_file(store.root.join("Shared.toml")).unwrap();
    git_ok(&home.join("sync-repo"), "add", ["add", "--force", "-A", "--", ":(literal)aster-sync/Shared.toml"]).unwrap();
    let store = Store::git(&home, repository).unwrap();
    assert_eq!(store.read("Shared").unwrap(), Some(text));
    store.delete("Shared", "home").unwrap();
    assert_eq!(other_machine(&dir, repository).read("Shared").unwrap(), None);
    assert_eq!(Store::git(&home, repository).unwrap().read("Shared").unwrap(), None);
}

#[test]
fn a_first_snapshot_that_was_staged_and_then_lost_does_not_stop_sync() {
    let Some((_dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    let store = Store::git(&home, repository).unwrap();
    set_identity(&store, "Aster Test");
    let text = sync::extract_at("", &[], "home", 1).unwrap();
    fs::create_dir_all(&store.root).unwrap();
    fs::write(store.root.join("Shared.toml"), &text).unwrap();
    git_ok(&home.join("sync-repo"), "add", ["add", "-A"]).unwrap();
    fs::remove_file(store.root.join("Shared.toml")).unwrap();
    let store = Store::git(&home, repository).unwrap();
    store.write("Shared", &text, true, "home").unwrap();
    assert_eq!(store.read("Shared").unwrap(), Some(text));
}

#[test]
fn a_rejected_deletion_leaves_the_snapshot_and_one_left_by_the_previous_version_is_sent() {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    let store = Store::git(&home, repository).unwrap();
    set_identity(&store, "Aster Test");
    for name in ["Kept", "Gone", "Refused"] { store.write(name, &sync::extract_at("", &[], "home", 1).unwrap(), true, "home").unwrap(); }
    reject_pushes(&remote, true);
    for _ in 0..2 { assert_eq!(Store::git(&home, repository).unwrap().delete("Refused", "home"), Err(Issue::Git("push"))); }
    reject_pushes(&remote, false);
    commit_like_the_previous_version(&store, "Gone", None);
    let names = || other_machine(&dir, repository).list().unwrap().into_iter().map(|entry| entry.name).collect::<BTreeSet<_>>();
    let store = Store::git(&home, repository).unwrap();
    assert_eq!(names(), BTreeSet::from(["Kept", "Refused"].map(String::from)));
    store.delete("Refused", "home").unwrap();
    assert_eq!(names(), BTreeSet::from(["Kept".to_owned()]));
}

fn local_opacity(home: &Path) -> f32 {
    aster_core::config::Config::parse(&fs::read_to_string(home.join("config.toml")).unwrap()).unwrap().appearance.opacity
}

fn set_local_opacity(home: &Path, opacity: f32) {
    let path = home.join("config.toml");
    let mut config = aster_core::config::Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    config.appearance.opacity = opacity;
    fs::write(path, config.to_text()).unwrap();
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Left { Nothing, Commit, File }

fn newer_settings_win_over_a_late_snapshot(synced_before: bool, manual: bool) {
    for left in [Left::Nothing, Left::Commit, Left::File] { newer_settings_win(synced_before, manual, left); }
}

fn newer_settings_win(synced_before: bool, manual: bool, left: Left) {
    if left == Left::File && !synced_before { return; }
    let case = format!("synced before {synced_before}, manual {manual}, left in the clone {left:?}");
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    set_identity(&Store::git(&home, repository).unwrap(), "Aster Test");
    let config = automatic_git(&home, repository, 0.4);
    if synced_before { automatic_pass(&home, &config.sync).unwrap(); }
    set_local_opacity(&home, 0.5);
    reject_pushes(&remote, true);
    let failed = if manual {
        let access = Mutex::new(crate::config_file::ConfigAccess::default());
        perform(&home.join("config.toml"), &access, "Desk", &config.sync, Operation::Upload { name: "Shared".into(), new: false })
    } else {
        automatic_pass(&home, &config.sync)
    };
    assert!(matches!(failed, Err(Issue::Git("push"))), "{case}");
    if left != Left::Nothing { commit_the_refused_snapshot(&home); }
    if left == Left::File { git_ok(&home.join("sync-repo"), "reset", ["reset", "--soft", "HEAD~1"]).unwrap(); }
    set_local_opacity(&home, 0.6);
    assert!(matches!(automatic_pass(&home, &config.sync), Err(Issue::Git("push"))), "{case}");
    reject_pushes(&remote, false);
    let report = automatic_pass(&home, &config.sync).unwrap();
    assert_eq!((report.applied, report.conflict), (false, None), "{case}");
    assert_eq!(local_opacity(&home), 0.6, "{case}");
    let other = other_machine(&dir, repository);
    assert_eq!(opacity(&other.read("Shared").unwrap().unwrap()), 0.6, "{case}");
    assert_eq!(other.list().unwrap().len(), 1, "{case}");
    assert!(automatic_pass(&home, &config.sync).unwrap().saved.is_none(), "{case}");
}

#[test]
fn newer_settings_win_over_a_first_snapshot_that_was_sent_late() { newer_settings_win_over_a_late_snapshot(false, false); }

#[test]
fn newer_settings_win_over_an_automatic_snapshot_that_was_sent_late() { newer_settings_win_over_a_late_snapshot(true, false); }

#[test]
fn newer_settings_win_over_a_manual_snapshot_that_was_sent_late() { newer_settings_win_over_a_late_snapshot(true, true); }

#[test]
fn a_late_snapshot_still_conflicts_with_a_change_from_another_machine() {
    for left in [Left::Nothing, Left::Commit] { a_late_snapshot_conflicts(left); }
}

fn a_late_snapshot_conflicts(left: Left) {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    set_identity(&Store::git(&home, repository).unwrap(), "Aster Test");
    let config = automatic_git(&home, repository, 0.4);
    automatic_pass(&home, &config.sync).unwrap();
    set_local_opacity(&home, 0.5);
    reject_pushes(&remote, true);
    assert!(automatic_pass(&home, &config.sync).is_err());
    reject_pushes(&remote, false);
    if left == Left::Commit { commit_the_refused_snapshot(&home); }
    set_local_opacity(&home, 0.6);
    let laptop = sync::extract_at("[appearance]\nopacity = 0.8\n", &config.sync.parts, "Laptop", 7).unwrap();
    other_machine(&dir, repository).write("Shared", &laptop, false, "Laptop").unwrap();
    let report = automatic_pass(&home, &config.sync).unwrap();
    assert!(report.applied && report.conflict.is_some());
    assert_eq!(local_opacity(&home), 0.8);
    let other = other_machine(&dir, repository);
    let mut kept: Vec<_> = other.list().unwrap().into_iter().map(|entry| opacity(&other.read(&entry.name).unwrap().unwrap())).collect();
    kept.sort_by(f32::total_cmp);
    assert_eq!(kept, if left == Left::Commit { vec![0.5, 0.6, 0.8] } else { vec![0.6, 0.8] });
}

#[test]
fn a_snapshot_downloaded_later_replaces_the_memory_of_the_one_sent() {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    set_identity(&Store::git(&home, repository).unwrap(), "Aster Test");
    let config = automatic_git(&home, repository, 0.4);
    automatic_pass(&home, &config.sync).unwrap();
    let sent = other_machine(&dir, repository).read("Shared").unwrap().unwrap();
    let laptop = sync::extract_at("[appearance]\nopacity = 0.8\n", &config.sync.parts, "Laptop", 7).unwrap();
    other_machine(&dir, repository).write("Shared", &laptop, false, "Laptop").unwrap();
    assert!(automatic_pass(&home, &config.sync).unwrap().applied);
    other_machine(&dir, repository).write("Shared", &sent, false, "Laptop").unwrap();
    assert!(automatic_pass(&home, &config.sync).unwrap().applied);
    assert_eq!(local_opacity(&home), 0.4);
}

fn newer_settings_survive_a_failed_write(synced_before: bool, manual: bool) {
    let case = format!("synced before {synced_before}, manual {manual}");
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    let store = Store::git(&home, repository).unwrap();
    set_identity(&store, "Aster Test");
    let config = automatic_git(&home, repository, 0.4);
    if synced_before { automatic_pass(&home, &config.sync).unwrap(); }
    set_local_opacity(&home, 0.5);
    reject_pushes(&remote, true);
    assert!(matches!(automatic_pass(&home, &config.sync), Err(Issue::Git("push"))), "{case}");
    reject_pushes(&remote, false);
    set_local_opacity(&home, 0.6);
    set_identity(&store, "");
    let failed = if manual {
        let access = Mutex::new(crate::config_file::ConfigAccess::default());
        perform(&home.join("config.toml"), &access, "Desk", &config.sync, Operation::Upload { name: "Shared".into(), new: false })
    } else {
        automatic_pass(&home, &config.sync)
    };
    assert!(matches!(failed, Err(Issue::Git("commit"))), "{case}");
    set_identity(&store, "Aster Test");
    let report = automatic_pass(&home, &config.sync).unwrap();
    assert_eq!((report.applied, report.conflict), (false, None), "{case}");
    assert_eq!(local_opacity(&home), 0.6, "{case}");
    assert_eq!(opacity(&other_machine(&dir, repository).read("Shared").unwrap().unwrap()), 0.6, "{case}");
}

#[test]
fn newer_settings_survive_a_failed_write_after_a_late_first_delivery() { newer_settings_survive_a_failed_write(false, false); }

#[test]
fn newer_settings_survive_a_failed_automatic_write_after_a_late_delivery() { newer_settings_survive_a_failed_write(true, false); }

#[test]
fn newer_settings_survive_a_failed_manual_write_after_a_late_delivery() { newer_settings_survive_a_failed_write(true, true); }

#[test]
fn git_sync_waits_until_another_process_finishes_its_operation() {
    let dir = TempDir::new();
    let config = automatic_git(&dir.0, "unused", 0.5);
    fs::write(dir.0.join("sync-repo"), "not a checkout").unwrap();
    let held = lock_file(&dir.0.join("sync-repo.lock")).unwrap();
    let polls = std::cell::Cell::new(0);
    let waiting = crate::command_output::within(Duration::from_secs(30), move || { polls.set(polls.get() + 1); polls.get() > 20 }, || automatic_pass(&dir.0, &config.sync));
    assert!(matches!(waiting, Err(Issue::Changed)));
    drop(held);
    assert!(matches!(automatic_pass(&dir.0, &config.sync), Err(Issue::StorePath)));
}

const SURROUNDING: &str = "ASTER_SYNC_TEST_SURROUNDING";

#[test]
fn git_sync_started_from_another_repository_leaves_that_repository_alone() {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let project = dir.0.join("project");
    fs::create_dir(&project).unwrap();
    git_ok(&project, "init", ["init", "--initial-branch=main"]).unwrap();
    add_config(&project.join(".git"), "[user]\n\tname = Project Owner\n\temail = owner@example.invalid");
    fs::write(project.join("file.txt"), "project").unwrap();
    git_ok(&project, "add", ["add", "file.txt"]).unwrap();
    git_ok(&project, "commit", ["commit", "-m", "first"]).unwrap();
    let state = || ["HEAD", "index", "config", "refs/heads/main"].map(|file| fs::read(project.join(".git").join(file)).unwrap());
    let before = state();
    set_identity(&Store::git(&home, remote.to_str().unwrap()).unwrap(), "Aster Test");
    let output = Command::new(std::env::current_exe().unwrap()).args(["--exact", "sync::tests::git_sync_inside_another_repository", "--nocapture"])
        .env(SURROUNDING, &dir.0).output().unwrap();
    assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(state() == before);
    assert_eq!(other_machine(&dir, remote.to_str().unwrap()).read("Shared").unwrap(), Some(sync::extract_at("", &[], "home", 1).unwrap()));
}

#[test]
fn git_sync_inside_another_repository() {
    let Some(dir) = std::env::var_os(SURROUNDING).map(PathBuf::from) else { return };
    let metadata = dir.join("project/.git");
    for (key, value) in [("GIT_DIR", metadata.clone()), ("GIT_WORK_TREE", dir.join("project")), ("GIT_INDEX_FILE", metadata.join("index")), ("GIT_COMMON_DIR", metadata)] {
        std::env::set_var(key, value);
    }
    let store = Store::git(&dir.join("home"), dir.join("remote").to_str().unwrap()).unwrap();
    store.write("Shared", &sync::extract_at("", &[], "home", 1).unwrap(), true, "home").unwrap();
}

const LOCK_OWNER: &str = "ASTER_SYNC_TEST_LOCK";

#[test]
fn a_killed_process_does_not_keep_the_git_sync_lock() {
    use std::io::BufRead;
    let dir = TempDir::new();
    let config = automatic_git(&dir.0, "unused", 0.5);
    fs::write(dir.0.join("sync-repo"), "not a checkout").unwrap();
    let lock = dir.0.join("sync-repo.lock");
    let mut owner = Command::new(std::env::current_exe().unwrap()).args(["--exact", "sync::tests::git_sync_lock_owner", "--nocapture"])
        .env(LOCK_OWNER, &lock).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let locked = io::BufReader::new(owner.stdout.take().unwrap()).lines().any(|line| line.unwrap().contains("locked"));
    let refused = try_lock_file(&lock).unwrap().is_none();
    owner.kill().unwrap();
    owner.wait().unwrap();
    assert!(locked && refused);
    assert!(lock.exists());
    assert!(matches!(automatic_pass(&dir.0, &config.sync), Err(Issue::StorePath)));
}

#[test]
fn git_sync_lock_owner() {
    let Some(path) = std::env::var_os(LOCK_OWNER) else { return };
    let _held = lock_file(Path::new(&path)).unwrap();
    println!("locked");
    io::stdin().read_line(&mut String::new()).unwrap();
}

#[test]
fn saved_fingerprints_do_not_change_between_builds() {
    assert_eq!(fingerprint("snapshot"), 0x0d78_12ea_8367_ace7);
    assert_eq!(fingerprint(String::from("снимок\n")), 0x6b1e_f8bb_692e_6229);
    assert_eq!(fingerprint(("a", 1_u32, vec!["b"])), 0xf3f6_08be_76e0_f185);
}

#[test]
fn the_first_pass_with_a_section_list_loses_nothing_on_either_machine() {
    use aster_core::config::Config;
    use aster_core::sync::Part;
    let parts = [Part::Terminal];
    for (case, remote) in [
        ("untouched", None),
        ("other sections", Some("[terminal]\nfont-size = 20.0\n[logging]\nmode = 'raw-bytes'\n")),
        ("same section", Some("[terminal]\nfont-size = 20.0\n[snippets.mine]\ntext = 'theirs'\n")),
    ] {
        let dir = TempDir::new();
        let path = dir.0.join("config.toml");
        let store = Store::folder(&dir.0).unwrap();
        let mut config = Config { sync: Preferences {
            backend: Backend::Folder, folder: dir.0.to_string_lossy().into_owned(), name: "Shared".into(), parts: parts.to_vec(), automatic: true, ..Default::default()
        }, ..Default::default() };
        config.snippets.insert("mine".into(), aster_core::config::Snippet { text: "text".into(), tags: Vec::new() });
        let text = config.to_text();
        fs::write(&path, &text).unwrap();
        let old = sync::extract_at(&text, &parts, "", 0).unwrap();
        store.write("Shared", &old, true, "Laptop").unwrap();
        let base = Baseline { target: baseline_target(&config.sync, "Shared"), local: fingerprint(&old), remote: Some(fingerprint(&old)), saved: Some(3), sections: None, place: None, known: Default::default(), refused: false };
        write_baseline(&dir.0.join("sync-state.json"), &base).unwrap();
        let id = fingerprint(&old).to_string();
        let laptop = |text: &str| sync::Plan::new(text, Some(sync::Snapshot { text: &old, id: &id }), &parts, Some(sync::Base { sections: None, snapshot: &id }), None, "laptop").unwrap().snapshot("Laptop", 10).unwrap();
        if let Some(remote) = remote { store.write("Shared", &laptop(remote), false, "Laptop").unwrap(); }
        let run = || perform(&path, &Mutex::new(crate::config_file::ConfigAccess::default()), "Desk", &config.sync, Operation::Automatic).unwrap();
        let report = run();
        let saved = Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        let shared = store.read("Shared").unwrap().unwrap();
        assert_eq!((report.applied, report.conflict.is_some()), (remote.is_some(), case == "same section"), "{case}");
        if remote.is_some() { assert_eq!(saved.terminal.font_size, 20.0, "{case}"); }
        assert!(shared.contains("[snippets.mine]"), "{case}");
        if let Some(copy) = &report.conflict { assert!(store.read(copy).unwrap().unwrap().contains("text = \"text\"")); }
        assert_eq!(saved.snippets["mine"].text, if case == "same section" { "theirs" } else { "text" }, "{case}");
        assert_eq!(run().saved, None, "{case}");
    }
}

#[test]
fn a_chosen_snapshot_keeps_a_section_until_both_sides_have_agreed_on_it() {
    use aster_core::config::Config;
    use aster_core::sync::Part;
    let dir = TempDir::new();
    let path = dir.0.join("config.toml");
    let store = Store::folder(&dir.0).unwrap();
    let mut config = Config { sync: Preferences {
        backend: Backend::Folder, folder: dir.0.to_string_lossy().into_owned(), name: "Shared".into(), parts: vec![Part::Terminal], ..Default::default()
    }, ..Default::default() };
    config.snippets.insert("mine".into(), aster_core::config::Snippet { text: "text".into(), tags: Vec::new() });
    fs::write(&path, config.to_text()).unwrap();
    let remote = sync::full_snapshot("[terminal]\nfont-size = 20.0\n", None, &[Part::Terminal], "laptop", "Laptop", 10).unwrap();
    store.write("Shared", &remote, true, "Laptop").unwrap();
    let run = |operation| perform(&path, &Mutex::new(crate::config_file::ConfigAccess::default()), "Desk", &config.sync, operation).unwrap();
    for (upload, kept) in [(false, true), (false, true), (true, false)] {
        if upload { run(Operation::Upload { name: "Shared".into(), new: false }); }
        store.write("Shared", &remote, false, "Laptop").unwrap();
        run(Operation::Download("Shared".into()));
        let saved = Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!((saved.terminal.font_size, saved.snippets.contains_key("mine")), (20.0, kept));
    }
}

#[test]
fn a_waiting_snapshot_pushed_after_another_machine_changes_nothing_in_the_clone() {
    let Some((_dir, remote, home)) = git_fixture() else { return };
    let other = home.with_file_name("other");
    fs::create_dir(&other).unwrap();
    let address = remote.to_string_lossy().into_owned();
    let open = |home: &Path| Store::git(home, &address).unwrap();
    let [first, second, third] = [10, 11, 12].map(|saved| sync::extract_at("", &[], "desk", saved).unwrap());
    for home in [&home, &other] { set_identity(&open(home), "Aster Test"); }
    open(&home).write("Shared", &first, true, "desk").unwrap();
    let store = open(&home);
    open(&other).write("Shared", &second, false, "travel").unwrap();
    let head = git_head(&home.join("sync-repo"), "HEAD").unwrap();
    assert_eq!(store.write_snapshot("Shared", &third, false, "desk", Some(Some(&first))), Err(Issue::StoreChanged));
    assert_eq!(git_head(&home.join("sync-repo"), "HEAD").unwrap(), head);
    assert_eq!(store.read("Shared").unwrap(), Some(first));
    let store = open(&home);
    assert_eq!(store.read("Shared").unwrap().as_ref(), Some(&second));
    store.write_snapshot("Shared", &third, false, "desk", Some(Some(&second))).unwrap();
    assert_eq!([open(&home), open(&other)].map(|store| store.read("Shared").unwrap()), [Some(third.clone()), Some(third)]);
    assert!(!home.join("sync-repo/.git/aster-offer").exists());
}

#[test]
fn a_waiting_section_is_signed_when_the_repository_signs_its_commits() {
    let Some((dir, remote, home)) = git_fixture() else { return };
    let repository = remote.to_str().unwrap();
    let key = dir.0.join("key");
    let made = Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"]).arg(&key).output().ok().filter(|output| output.status.success());
    if prerequisite(made, "ssh-keygen").is_none() { return; }
    let allowed = dir.0.join("allowed");
    fs::write(&allowed, format!("* {}", fs::read_to_string(key.with_extension("pub")).unwrap())).unwrap();
    let unix = |path: &Path| path.to_string_lossy().replace('\\', "/");
    let sign = |store: &Store, sign: bool| {
        for (name, value) in [("gpg.format", "ssh".to_owned()), ("user.signingkey", unix(&key)), ("commit.gpgsign", sign.to_string()), ("gpg.ssh.allowedSignersFile", unix(&allowed)), ("merge.verifySignatures", "true".into())] {
            git_ok(store.root.parent().unwrap(), "config", ["config", name, &value]).unwrap();
        }
    };
    let config = automatic_git(&home, repository, 0.4);
    let store = Store::git(&home, repository).unwrap();
    set_identity(&store, "Aster Test");
    sign(&store, true);
    let mut own = config.clone();
    own.font.faint_opacity = 0.3;
    fs::write(home.join("config.toml"), own.to_text()).unwrap();
    let other = other_machine(&dir, repository);
    sign(&other, true);
    let laptop = sync::extract_at("[appearance]\nopacity = 0.8\n", &config.sync.parts, "Laptop", 7).unwrap();
    other.write("Shared", &laptop, false, "Laptop").unwrap();
    perform(&home.join("config.toml"), &Mutex::default(), "Desk", &config.sync, Operation::Download("Shared".into())).unwrap();
    for _ in 0..3 { automatic_pass(&home, &config.sync).unwrap(); }
    let sent = other_machine(&dir, repository);
    assert!(sent.read("Shared").unwrap().unwrap().contains("faint-opacity"));
    let log = git_ok(sent.root.parent().unwrap(), "log", ["log", "--format=%G?"]).unwrap();
    assert_eq!(String::from_utf8(log.stdout).unwrap(), "G\nG\n");
    sign(&store, false);
    set_local_opacity(&home, 0.5);
    for _ in 0..2 { automatic_pass(&home, &config.sync).unwrap(); }
}
