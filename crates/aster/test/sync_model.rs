use super::{git_ok, set_identity, TempDir};
use crate::sync::{baseline_target, fingerprint, perform, Store};
use crate::https_sync::exchange;
use aster_core::sync::{self, Backend, Direction, Issue, Operation, Part, Preferences, Report};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use toml::{Table, Value};

#[path = "../../aster-vt/test/random.rs"]
mod random;

const NAME: &str = "Shared";
const NAMES: [&str; 3] = [NAME, "Other", "Work"];
const URL: &str = "https://sync.example/config";
const PARTS: [Part; 2] = [Part::Profiles, Part::Terminal];
const PART_SETS: [&[Part]; 7] = [&PARTS, &[Part::Profiles], &[Part::Terminal], &[Part::Shortcuts], &[Part::Shortcuts, Part::Terminal], &[Part::Shortcuts, Part::Profiles],
    &[Part::Shortcuts, Part::Profiles, Part::Terminal]];
const OLD_SECTIONS: [(Part, &str); 10] = [(Part::Shortcuts, "hotkeys"), (Part::Profiles, "profiles"), (Part::Profiles, "hidden-profiles"), (Part::Profiles, "builtin-profiles"),
    (Part::Profiles, "groups"), (Part::Profiles, "profile-defaults"), (Part::Terminal, "terminal"), (Part::Terminal, "ssh"), (Part::Terminal, "panes"), (Part::Terminal, "mouse")];
const EDITED: [(Part, &str); 7] = [(Part::Profiles, "profiles"), (Part::Profiles, "groups"), (Part::Terminal, "terminal"), (Part::Terminal, "snippets"),
    (Part::Terminal, "quick-select"), (Part::Terminal, "logging"), (Part::Shortcuts, "macros")];

struct Machine {
    name: String,
    dir: PathBuf,
    prefs: Preferences,
    old: bool,
    met: BTreeSet<&'static str>,
    met_as: String,
    unsent: BTreeMap<&'static str, Option<String>>,
    waiting: BTreeSet<&'static str>,
    seen: Seen,
    rest: Rest,
    pending: Option<(String, Rest)>,
    closed: bool,
}

#[derive(Clone, Default)]
struct Rest {
    name: String,
    parts: Vec<Part>,
    old: bool,
    sections: BTreeMap<&'static str, (Option<String>, bool)>,
}

#[derive(Default)]
struct Seen {
    name: String,
    snapshot: Option<String>,
    version: Option<String>,
    sections: BTreeMap<&'static str, Agreed>,
}

type Agreed = (Option<String>, Option<String>);

struct World {
    dir: TempDir,
    backend: Backend,
    web: RefCell<Option<String>>,
    version: Cell<u32>,
    machines: Vec<Machine>,
    values: usize,
    live: BTreeSet<String>,
    strict: bool,
    deleted: bool,
    anew: BTreeSet<String>,
    refusing: bool,
    writes: Cell<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Choice { Upload, Download }

#[derive(Clone, Copy, PartialEq)]
enum Break { None, Lost, After(usize) }

fn value(section: &str, id: &str) -> Value {
    let text = match section {
        "profiles" | "groups" => format!("v = [{{ id = '{id}', name = '{id}' }}]"),
        "macros" => format!("v = [{{ name = '{id}', steps = ['copy'] }}]"),
        "terminal" => format!("v = {{ font = '{id}' }}"),
        "snippets" => format!("v = {{ mine = {{ text = '{id}' }} }}"),
        "quick-select" => format!("v = {{ patterns = ['{id}'] }}"),
        _ => format!("v = {{ file-name = '{id}' }}"),
    };
    text.parse::<Table>().unwrap().remove("v").unwrap()
}

fn id(value: &Value) -> String {
    let text = value.to_string();
    let start = text.find("value-").unwrap();
    text[start..].split_inclusive('-').take(2).collect()
}

fn table(text: &str) -> Table { text.parse().unwrap() }

fn read_only(path: &Path, closed: bool) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_readonly(closed);
    fs::set_permissions(path, permissions).unwrap();
}

fn turned_away<T>(result: &Result<T, Issue>) -> bool { matches!(result, Err(Issue::Http(405) | Issue::Denied(_) | Issue::Git("push"))) }

fn hex(text: &str) -> String { Sha256::digest(text.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect() }

fn old_keys(parts: &[Part]) -> Vec<&'static str> { OLD_SECTIONS.iter().filter(|(part, _)| parts.contains(part)).map(|(_, key)| *key).collect() }

fn carried_parts(snapshot: &Table) -> Vec<Part> { snapshot["sync"]["parts"].clone().try_into().unwrap() }

fn old_snapshot(text: &str, parts: &[Part], machine: &str, saved: u32) -> String {
    let keys = old_keys(parts);
    let mut snapshot: Table = table(text).into_iter().filter(|(key, _)| keys.contains(&key.as_str())).collect();
    let header = Table::from_iter([("machine", Value::from(machine)), ("saved", saved.into()), ("schema", sync::metadata(&sync::extract("", &[])).unwrap().schema.into()),
        ("parts", Value::try_from(parts).unwrap())].map(|(key, value)| (key.to_owned(), value)));
    snapshot.insert("sync".into(), Value::Table(header));
    toml::to_string_pretty(&snapshot).unwrap()
}

fn old_merge(text: &str, parts: &[Part], remote: &str) -> String {
    let (mut local, mut remote) = (table(text), table(remote));
    let carried = carried_parts(&remote);
    for key in old_keys(&parts.iter().copied().filter(|part| carried.contains(part)).collect::<Vec<_>>()) {
        local.remove(key);
        if let Some(value) = remote.remove(key) { local.insert(key.into(), value); }
    }
    toml::to_string_pretty(&local).unwrap()
}

fn carried(snapshot: &Table) -> BTreeSet<String> {
    match snapshot["sync"].get("sections") {
        Some(sections) => sections.as_table().unwrap().keys().cloned().collect(),
        None => old_keys(&carried_parts(snapshot)).into_iter().map(str::to_owned).collect(),
    }
}

fn agreed(snapshot: &str, section: &str) -> Agreed {
    let stored = table(snapshot);
    let origin = match stored["sync"].get("sections") {
        Some(sections) => sections.get(section).map(|origin| origin.as_str().unwrap().to_owned()),
        None => carried(&stored).contains(section).then(|| hex(snapshot)),
    };
    (stored.get(section).map(id), origin)
}

impl World {
    fn new(backend: Backend, machines: usize) -> Self {
        let dir = TempDir::new();
        let store = dir.0.join("store");
        fs::create_dir(&store).unwrap();
        if backend == Backend::Git { git_ok(&store, "init", ["init", "--bare", "--initial-branch=main"]).unwrap(); }
        let address = store.to_string_lossy().into_owned();
        let prefs = Preferences { backend, folder: address.clone(), repository: address.clone(), url: URL.into(), name: NAME.into(), parts: PARTS.to_vec(), automatic: true };
        let config = aster_core::config::Config { sync: prefs.clone(), ..Default::default() }.to_text();
        let machines = (0..machines).map(|number| {
            let name = format!("machine-{number}");
            let dir = dir.0.join(&name);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("config.toml"), &config).unwrap();
            if backend == Backend::Git { set_identity(&Store::git(&dir, &address).unwrap(), "Aster Test"); }
            Machine { name, dir, prefs: prefs.clone(), old: backend != Backend::Git, met: BTreeSet::new(), met_as: String::new(), unsent: BTreeMap::new(), waiting: BTreeSet::new(), seen: Seen::default(), rest: Rest::default(), pending: None, closed: false }
        }).collect();
        Self { dir, backend, web: RefCell::default(), version: Cell::default(), machines, values: 0, live: BTreeSet::new(), strict: true, deleted: false, anew: BTreeSet::new(), refusing: false, writes: Cell::default() }
    }

    fn https(&self) -> bool { self.backend == Backend::Https }

    fn config(&self, machine: usize) -> PathBuf { self.machines[machine].dir.join("config.toml") }

    fn text(&self, machine: usize) -> String { fs::read_to_string(self.config(machine)).unwrap() }

    fn section(&self, machine: usize, section: &str) -> Option<String> { table(&self.text(machine)).get(section).map(id) }

    fn selected(&self, machine: usize) -> Vec<&'static str> {
        EDITED.iter().filter(|(part, _)| self.machines[machine].prefs.parts.contains(part)).map(|(_, section)| *section).collect()
    }

    fn shut(&self, closed: bool) {
        let store = self.dir.0.join("store");
        match self.backend {
            Backend::Git if closed => { git_ok(&store, "config", ["--git-dir=.", "config", "receive.hideRefs", "refs/heads"]).unwrap(); }
            Backend::Git => { git_ok(&store, "config", ["--git-dir=.", "config", "receive.hideRefs", "refs/none"]).unwrap(); }
            Backend::Folder => {
                let lock = store.join(".aster-sync.lock");
                if !lock.exists() { fs::write(&lock, []).unwrap(); }
                read_only(&lock, closed);
            }
            _ => {}
        }
    }

    fn close(&mut self, closed: bool) {
        for machine in &mut self.machines { machine.closed = closed; }
        self.refusing = true;
    }

    fn folder(&self) -> Store { Store::folder(&self.dir.0.join("store")).unwrap() }

    fn snapshots(&self) -> BTreeMap<String, String> {
        match self.backend {
            Backend::Https => self.web.borrow().iter().map(|text| (NAME.to_owned(), text.clone())).collect(),
            Backend::Git => {
                let show = |args: &[&str]| git_ok(&self.dir.0.join("store"), "show", [&["--git-dir=."], args].concat()).map(|output| String::from_utf8(output.stdout).unwrap());
                let list = if show(&["branch", "--list", "main"]).unwrap().is_empty() { String::new() } else { show(&["ls-tree", "-r", "-z", "--name-only", "main"]).unwrap() };
                list.split('\0').filter_map(|path| Some((path.strip_prefix("aster-sync/")?.strip_suffix(".toml")?.to_owned(), show(&["show", &format!("main:{path}")]).unwrap()))).collect()
            }
            _ => {
                let store = self.folder();
                store.list().unwrap().into_iter().map(|entry| { let text = store.read(&entry.name).unwrap().unwrap(); (entry.name, text) }).collect()
            }
        }
    }

    fn stored(&self, machine: usize) -> Option<String> {
        if self.https() { return self.web.borrow().clone(); }
        self.snapshots().remove(&self.machines[machine].prefs.name)
    }

    fn put(&self, name: &str, text: String) {
        if self.https() {
            *self.web.borrow_mut() = Some(text);
            self.version.set(self.version.get() + 1);
        } else {
            self.folder().write(name, &text, false, "old").unwrap();
        }
    }

    fn tag(&self) -> Option<String> { self.web.borrow().as_ref().map(|_| format!("\"{}\"", self.version.get())) }

    fn files(&self) -> BTreeMap<String, String> {
        let mut files: BTreeMap<_, _> = (0..self.machines.len()).map(|number| (self.machines[number].name.clone(), self.text(number))).collect();
        files.extend(self.snapshots());
        files
    }

    fn change(&self, machine: usize, change: impl FnOnce(&mut Table)) {
        self.lock(machine, false);
        let mut config = table(&self.text(machine));
        change(&mut config);
        fs::write(self.config(machine), toml::to_string_pretty(&config).unwrap()).unwrap();
    }

    fn lock(&self, machine: usize, locked: bool) {
        read_only(&self.config(machine), locked);
    }

    fn locked(&self, machine: usize) -> bool { fs::metadata(self.config(machine)).unwrap().permissions().readonly() }

    fn edit(&mut self, machine: usize, section: &'static str, keep: bool) {
        if let Some(old) = self.section(machine, section) { self.live.remove(&old); }
        let added = keep.then(|| {
            self.values += 1;
            format!("value-{}-", self.values)
        });
        self.change(machine, |config| {
            config.remove(section);
            if let Some(id) = &added { config.insert(section.into(), value(section, id)); }
        });
        self.machines[machine].unsent.insert(section, added.clone());
        self.machines[machine].waiting.remove(section);
        self.live.extend(added);
    }

    fn configure(&mut self, machine: usize, change: impl FnOnce(&mut Preferences)) {
        change(&mut self.machines[machine].prefs);
        let sync = Value::try_from(&self.machines[machine].prefs).unwrap();
        self.change(machine, |config| { config.insert("sync".into(), sync); });
    }

    fn delete(&mut self, name: &str) {
        match self.backend {
            Backend::Https => { self.web.take(); }
            Backend::Git => {
                let dir = self.machines[0].dir.clone();
                match Store::git(&dir, &self.machines[0].prefs.repository).and_then(|store| store.delete(name, "machine-0")) { Ok(()) | Err(Issue::Missing) => {} result => result.unwrap() }
            }
            _ => if self.folder().read(name).unwrap().is_some() { self.folder().delete(name, "user").unwrap(); }
        }
        self.deleted = true;
        self.forget_lost();
    }

    fn forget_lost(&mut self) {
        let files = self.files();
        self.live.retain(|id| files.values().any(|text| text.contains(id.as_str())));
    }

    fn forget_unseen(&mut self, machine: usize, missing: bool) {
        if self.strict { return; }
        self.forget_lost();
        let name = self.machines[machine].prefs.name.clone();
        let Some(stored) = self.stored(machine).map(|text| table(&text)) else { return };
        if stored["sync"].get("sections").is_some() { self.anew.remove(&name); }
        else if missing && self.deleted { self.anew.insert(name.clone()); }
        if !self.anew.contains(&name) { return; }
        for other in 0..self.machines.len() {
            if !self.https() && self.machines[other].prefs.name != name { continue; }
            for section in self.selected(other).into_iter().filter(|section| self.machines[other].met.contains(section)).collect::<Vec<_>>() {
                let (mine, theirs) = (self.section(other, section), stored.get(section).map(id));
                if let Some(mine) = mine.filter(|mine| theirs.is_some_and(|theirs| theirs != *mine)) { self.live.remove(&mine); }
            }
        }
    }

    fn run(&self, machine: usize, operation: Operation, stop: Break) -> Result<Report, Issue> {
        let busy = Issue::from(std::io::Error::from(std::io::ErrorKind::TimedOut));
        let closed = self.machines[machine].closed;
        if closed { self.shut(true); }
        let left = Cell::new(if let Break::After(checks) = stop { checks } else { usize::MAX });
        let stopped = move || { left.set(left.get().saturating_sub(1)); left.get() == 0 };
        let result = crate::command_output::within(Duration::from_secs(300), stopped, || loop {
            let result = self.attempt(machine, operation.clone(), stop == Break::Lost);
            if result.as_ref().err() != Some(&busy) { return result; }
        });
        if closed { self.shut(false); }
        result
    }

    fn attempt(&self, machine: usize, operation: Operation, lost: bool) -> Result<Report, Issue> {
        let Machine { name, prefs, .. } = &self.machines[machine];
        let path = self.config(machine);
        if !self.https() { return perform(&path, &Mutex::default(), name, prefs, operation); }
        exchange(&path, &Mutex::default(), name, prefs, operation, |method, headers, body| {
            let fields = |tag: Option<String>| tag.map(|tag| ("ETag".to_owned(), tag)).into_iter().collect();
            if method == "GET" { return Ok(self.stored(machine).map_or((404, vec![], vec![]), |text| (200, fields(self.tag()), text.into_bytes()))); }
            self.writes.set(self.writes.get() + 1);
            if self.machines[machine].closed { return Ok((405, vec![], vec![])); }
            if self.tag().is_some() && headers.contains(&("If-None-Match".into(), "*".into())) { return Ok((412, vec![], vec![])); }
            if headers.iter().find(|(name, _)| name == "If-Match").map(|(_, value)| value.clone()) != self.tag() { return Ok((412, vec![], vec![])); }
            self.put(NAME, String::from_utf8(body.to_vec()).unwrap());
            if lost { return Err(Issue::Transport); }
            Ok((200, fields(self.tag()), vec![]))
        })
    }

    fn run_old(&self, machine: usize, choice: Option<Choice>) -> Result<(), Issue> {
        let Machine { name, dir, prefs, .. } = &self.machines[machine];
        let state = dir.join(if self.https() { format!("sync-https-{}.json", hex(URL)) } else { "sync-state.json".into() });
        let target: serde_json::Value = if self.https() { hex(&serde_json::json!([prefs.backend, prefs.url, prefs.name, prefs.parts]).to_string()).into() } else { baseline_target(prefs, &prefs.name).into() };
        let base: Option<serde_json::Value> = fs::read_to_string(&state).ok().map(|text| serde_json::from_str(&text).unwrap()).filter(|base: &serde_json::Value| base["target"] == target);
        let local = self.text(machine);
        let remote = self.stored(machine);
        let mark = |text: &str| {
            let text = old_snapshot(text, &prefs.parts, "", 0);
            if self.https() { hex(&text).into() } else { serde_json::Value::from(fingerprint(text)) }
        };
        let remote_mark = || if self.https() { self.tag().into() } else { serde_json::Value::from(self.stored(machine).map(fingerprint)) };
        let differs = remote.as_ref().is_none_or(|remote| mark(&old_merge(&local, &prefs.parts, remote)) != mark(&local));
        let changed = base.as_ref().map(|base| (base["local"] != mark(&local), base[if self.https() { "tag" } else { "remote" }] != remote_mark()));
        let direction = match (choice, &remote, changed) {
            (Some(Choice::Upload), ..) => Direction::Upload,
            (Some(Choice::Download), ..) => Direction::Download,
            (None, None, _) if self.https() => Direction::Upload,
            (None, _, None) if self.https() => Direction::Conflict,
            (None, _, Some((local, remote))) if self.https() => sync::decide(local, remote),
            (None, _, Some((local, _))) => sync::decide(local, differs && remote.is_some() && changed.unwrap().1),
            (None, _, None) if !differs => Direction::Nothing,
            (None, _, None) => sync::decide(remote.is_none() || mark(&local) != mark(""), remote.is_some()),
        };
        match direction {
            Direction::Nothing if remote.is_none() => return Ok(()),
            Direction::Nothing => {}
            Direction::Upload if self.machines[machine].closed => return Err(Issue::Http(405)),
            Direction::Upload => self.put(&prefs.name, old_snapshot(&local, &prefs.parts, name, 1)),
            Direction::Conflict if self.https() => return Err(Issue::HttpConflict(self.tag())),
            Direction::Conflict if self.machines[machine].closed => return Err(Issue::Http(405)),
            Direction::Download | Direction::Conflict => {
                if direction == Direction::Conflict {
                    self.version.set(self.version.get() + 1);
                    let copy = format!("{} (conflict {name} {})", prefs.name, self.version.get());
                    self.folder().write(&copy, &old_snapshot(&local, &prefs.parts, name, 1), true, name).unwrap();
                }
                fs::write(self.config(machine), old_merge(&local, &prefs.parts, &remote.unwrap())).unwrap();
            }
        }
        let base = serde_json::json!({ "target": target, "local": mark(&self.text(machine)), if self.https() { "tag" } else { "remote" }: remote_mark(), "saved": 1 });
        fs::write(&state, base.to_string()).unwrap();
        Ok(())
    }

    fn finish(&mut self, machine: usize, stop: Break, result: Result<(), Issue>) -> bool {
        match result {
            Err(Issue::HttpConflict(_)) if self.https() => return false,
            Err(Issue::Http(405) | Issue::Denied(_) | Issue::Git("push")) if self.machines[machine].closed => return true,
            Err(_) if stop != Break::None || self.locked(machine) => {}
            result => {
                result.unwrap();
                let selected = self.selected(machine);
                self.machines[machine].met.retain(|section| !selected.contains(section));
            }
        }
        let stored = self.stored(machine).map(|text| table(&text)).unwrap_or_default();
        let carried = if stored.is_empty() { BTreeSet::new() } else { carried(&stored) };
        let old = self.machines[machine].old;
        let met = self.selected(machine).into_iter().filter(|&section| if old { OLD_SECTIONS.iter().any(|(_, key)| *key == section) } else {
            carried.contains(section) && stored.get(section).map(id) == self.section(machine, section)
        }).collect();
        let machine = &mut self.machines[machine];
        if machine.met_as != machine.prefs.name { machine.met.clear(); }
        machine.met.extend::<BTreeSet<_>>(met);
        machine.met_as.clone_from(&machine.prefs.name);
        true
    }

    fn sync(&mut self, machine: usize, lost: bool) -> bool { self.sync_until(machine, if lost { Break::Lost } else { Break::None }) }

    fn sync_until(&mut self, machine: usize, stop: Break) -> bool {
        if !self.machines[machine].old {
            let calm = self.calm(machine).then(|| (self.own(machine), self.files().len()));
            let (closed, before, stored, edits) = (self.machines[machine].closed, self.own(machine), self.stored(machine), self.edits(machine));
            let met = stored.is_some() || self.record(machine).is_some();
            let same = self.record(machine).is_some_and(|rest| rest.parts == self.machines[machine].prefs.parts);
            let report = self.run(machine, Operation::Automatic, stop);
            let applied = report.as_ref().is_ok_and(|report| report.applied);
            let result = report.map(drop);
            if let Some(before) = calm {
                assert!(!matches!(result, Err(Issue::HttpConflict(_))), "machine {machine} asks about its own snapshot: {:#?}", self.files());
                assert_eq!((self.own(machine), self.files().len()), before, "machine {machine} took its own old values: {:#?}", self.files());
            }
            let whole = stop == Break::None && !self.locked(machine);
            if closed && whole {
                let edit = !edits.is_empty();
                match &result {
                    Ok(()) => assert!(!edit || applied, "machine {machine} says nothing about the edits of {edits:?}: {:#?}", self.files()),
                    Err(issue) => assert!(edit || !met, "machine {machine} reports {issue:?} without an edit: {:#?}", self.files()),
                }
            }
            if whole { assert_eq!(clone_state(self, machine), "", "machine {machine} leaves something in the clone, {result:?}"); }
            if closed && result.is_ok() { self.keeps_its_own(machine, &before); }
            self.rest(machine, result.is_ok(), false, stored, whole && result.is_ok());
            let (ended, whole) = (result.is_ok(), result.is_ok() && stop == Break::None);
            let done = self.finish(machine, stop, result);
            if closed && ended {
                let edits = self.edits(machine);
                if whole && !edits.is_empty() {
                    let next = self.run(machine, Operation::Automatic, Break::None).map(drop);
                    assert!(turned_away(&next) || matches!(next, Err(Issue::HttpConflict(_))), "machine {machine} forgets the edits of {edits:?}, {next:?}: {:#?}", self.files());
                    self.reached(machine);
                    return done;
                }
                if whole { self.receives(machine, same); }
                self.wait(machine, &edits);
            }
            if whole { self.settle(machine, true); } else { self.reached(machine); }
            if !whole && !self.https() && self.stored(machine) != self.machines[machine].seen.snapshot { self.machines[machine].seen.snapshot = None; }
            return done;
        }
        self.lock(machine, false);
        self.machines[machine].seen = Seen::default();
        let missing = self.stored(machine).is_none();
        let result = self.run_old(machine, None);
        if result.is_ok() { self.rest(machine, true, true, None, true); }
        self.forget_unseen(machine, missing);
        self.reached(machine);
        self.finish(machine, Break::None, result)
    }

    fn own(&self, machine: usize) -> BTreeMap<&'static str, Option<String>> { self.selected(machine).into_iter().map(|section| (section, self.section(machine, section))).collect() }

    fn reopen(&mut self) {
        self.close(false);
        self.refusing = false;
        for machine in &self.machines {
            for path in fs::read_dir(&machine.dir).unwrap().map(|entry| entry.unwrap().path()) {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if !name.starts_with("sync-") || !name.ends_with(".json") || name.ends_with("pending.json") { continue; }
                let mut state: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
                state["saved"] = 1.into();
                fs::write(&path, state.to_string()).unwrap();
            }
        }
    }

    fn forget(&mut self, machine: usize) {
        let Machine { dir, met, waiting, seen, rest, pending, .. } = &mut self.machines[machine];
        for path in fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()) {
            if path.extension().is_some_and(|extension| extension == "json") { fs::remove_file(path).unwrap(); }
        }
        met.clear();
        waiting.clear();
        (*seen, *rest, *pending) = (Seen::default(), Rest::default(), None);
    }

    fn calm(&mut self, machine: usize) -> bool {
        let Machine { prefs, seen, .. } = &mut self.machines[machine];
        if seen.name != prefs.name { *seen = Seen::default(); }
        let stored = self.stored(machine);
        let seen = &self.machines[machine].seen;
        stored.is_some_and(|stored| seen.snapshot.as_ref() == Some(&stored) && seen.version == self.tag() && self.selected(machine).into_iter().all(|section| seen.sections.get(section) == Some(&agreed(&stored, section))))
    }

    fn record(&self, machine: usize) -> Option<&Rest> {
        let Machine { rest, pending, prefs, .. } = &self.machines[machine];
        let stored = self.stored(machine);
        let delivered = pending.as_ref().filter(|(text, sent)| sent.name == prefs.name && stored.as_ref() == Some(text)).map(|(_, sent)| sent);
        delivered.or(Some(rest)).filter(|rest| rest.name == prefs.name && (!rest.old || rest.parts == prefs.parts))
    }

    fn edits(&self, machine: usize) -> Vec<&'static str> {
        let Some(rest) = self.record(machine) else { return Vec::new() };
        let stored = self.stored(machine);
        self.own(machine).into_iter().filter(|(section, own)| {
            let theirs = stored.as_ref().map(|stored| agreed(stored, section).0);
            rest.sections.get(section).is_some_and(|(value, sent)| value != own && (own.is_some() || *sent && (stored.is_some() || rest.parts == self.machines[machine].prefs.parts))) && theirs.as_ref() != Some(own)
        }).map(|(section, _)| section).collect()
    }

    fn rest(&mut self, machine: usize, ended: bool, accepted: bool, before: Option<String>, whole: bool) {
        let Some(stored) = self.stored(machine) else {
            if ended && self.machines[machine].closed { self.rest_without_a_snapshot(machine); }
            return;
        };
        let Machine { prefs, old, .. } = &self.machines[machine];
        let mut next = self.record(machine).cloned().unwrap_or_default();
        (next.name, next.parts, next.old) = (prefs.name.clone(), prefs.parts.clone(), *old);
        let known = if *old { old_keys(&prefs.parts) } else { self.selected(machine) };
        let delivered = !whole && before.as_ref() != Some(&stored);
        let own = self.own(machine);
        let recorded = |mut next: Rest, all: bool| {
            for (section, own) in own.iter().filter(|(section, _)| known.contains(section)) {
                let sent = *own == agreed(&stored, section).0;
                let edited = own.is_some() && next.sections.get(section).is_some_and(|(value, _)| value != own);
                if all || sent || !edited { next.sections.insert(section, (own.clone(), sent)); }
            }
            next
        };
        let (rest, sent) = (ended.then(|| recorded(next.clone(), accepted)), delivered.then(|| recorded(next, true)));
        let machine = &mut self.machines[machine];
        if let Some(rest) = rest { (machine.rest, machine.pending) = (rest, None); }
        if let Some(sent) = sent { machine.pending = Some((stored, sent)); }
    }

    fn rest_without_a_snapshot(&mut self, machine: usize) {
        let Some(mut rest) = self.record(machine).cloned() else { return };
        let (own, parts) = (self.own(machine), self.machines[machine].prefs.parts.clone());
        let covered = |section: &str| rest.parts == parts && rest.sections.get(section).is_some_and(|(_, sent)| *sent);
        if !self.https() && own.iter().all(|(section, own)| own.is_none() || covered(section)) { return; }
        if rest.parts != parts { rest.sections.values_mut().for_each(|(_, sent)| *sent = false); }
        for (section, own) in own { rest.sections.entry(section).or_insert((own, false)); }
        rest.parts = parts;
        rest.old = false;
        self.machines[machine].rest = rest;
    }

    fn keeps_its_own(&mut self, machine: usize, before: &BTreeMap<&'static str, Option<String>>) {
        for (section, now) in self.own(machine) {
            let Some(value) = before[section].as_ref().filter(|value| now.as_ref() != Some(*value)) else { continue };
            assert!(!self.machines[machine].unsent.contains_key(section), "machine {machine} replaces its own {value} in {section} without a copy: {:#?}", self.files());
            self.live.remove(value);
        }
    }

    fn receives(&self, machine: usize, same: bool) {
        if let Some(stored) = self.stored(machine).filter(|_| same) {
            let listed = table(&stored)["sync"].get("sections").is_some();
            for (section, own) in self.own(machine) {
                let (theirs, origin) = agreed(&stored, section);
                let Machine { unsent, waiting, .. } = &self.machines[machine];
                let kept = own.is_some() && (unsent.contains_key(section) || waiting.contains(section)) || theirs.is_none() && !listed;
                assert!(origin.is_none() || own == theirs || kept, "machine {machine} does not receive {section}: {:#?}", self.files());
            }
        }
        if self.backend == Backend::Git { return; }
        let state = || (self.files(), self.writes.get(), fs::read_dir(&self.machines[machine].dir).unwrap().map(|entry| fs::read(entry.unwrap().path()).unwrap()).collect::<Vec<_>>());
        let before = state();
        assert_eq!(self.run(machine, Operation::Automatic, Break::None).map(drop), Ok(()));
        assert!(state() == before, "machine {machine} writes again within the hour: {:#?}", self.files());
    }

    fn wait(&mut self, machine: usize, edits: &[&str]) {
        let stored = self.stored(machine);
        for (section, own) in self.own(machine) {
            if !edits.contains(&section) && stored.as_ref().is_none_or(|stored| own != agreed(stored, section).0) { self.machines[machine].waiting.insert(section); }
        }
    }

    fn reached(&mut self, machine: usize) {
        let Some(stored) = self.stored(machine) else { return };
        for (section, own) in self.own(machine) {
            if own == agreed(&stored, section).0 { self.machines[machine].unsent.remove(section); }
        }
    }

    fn settle(&mut self, machine: usize, automatic: bool) {
        let own = self.own(machine);
        let Some(stored) = self.stored(machine) else {
            let Machine { unsent, waiting, closed, .. } = &self.machines[machine];
            let recorded = self.record(machine).filter(|rest| rest.old).map(|rest| &rest.sections);
            let taken_for_agreed = |section, own| recorded.and_then(|sections| sections.get(section)).is_some_and(|(value, _)| value == own);
            assert!(*closed || own.iter().all(|(section, own)| own.is_none() || taken_for_agreed(section, own) || unsent.get(section) != Some(own) || self.refusing && waiting.contains(section)), "machine {machine} keeps an edit to itself: {:#?}", self.files());
            return;
        };
        for (section, own) in own {
            let entry = agreed(&stored, section);
            let sent = own == entry.0;
            let Machine { waiting, closed, .. } = &self.machines[machine];
            let excused = *closed || !automatic && self.https() || self.refusing && waiting.contains(section);
            assert!(sent || excused, "machine {machine} says nothing about {section} that is not sent: {:#?}", self.files());
            let Machine { unsent, waiting, seen, .. } = &mut self.machines[machine];
            if sent { unsent.remove(section); }
            if sent { waiting.remove(section); } else { waiting.insert(section); }
            if sent || entry.0.is_none() { seen.sections.insert(section, entry); } else { seen.sections.remove(section); }
        }
        let version = self.tag();
        let Machine { prefs, seen, .. } = &mut self.machines[machine];
        seen.name.clone_from(&prefs.name);
        seen.version = version;
        seen.snapshot = Some(stored);
    }

    fn choose(&mut self, machine: usize, choice: Choice) {
        self.lock(machine, false);
        let closed = self.machines[machine].closed;
        if closed && choice == Choice::Upload && self.machines[machine].old { return; }
        let stored = self.stored(machine).map(|text| table(&text));
        if stored.is_none() && choice == Choice::Download { return; }
        self.calm(machine);
        if let Some(stored) = stored.filter(|_| !closed || choice == Choice::Download) {
            let carried = carried(&stored);
            for section in self.selected(machine) {
                let (mine, theirs) = (self.section(machine, section), stored.get(section).map(id));
                let (loser, winner) = if choice == Choice::Upload { (theirs, mine) } else { (mine, theirs) };
                let Machine { old, met, met_as, prefs, .. } = &self.machines[machine];
                let met = *met_as == prefs.name && met.contains(section);
                let decided = if *old { OLD_SECTIONS.iter().any(|(_, key)| *key == section) } else { carried.contains(section) && (winner.is_some() || met) };
                if let Some(loser) = loser.filter(|_| decided) {
                    if Some(&loser) != winner.as_ref() { self.live.remove(&loser); }
                }
            }
        }
        let name = self.machines[machine].prefs.name.clone();
        let operation = match choice {
            Choice::Download => Operation::Download(name),
            Choice::Upload if self.https() => Operation::KeepLocal(self.tag()),
            Choice::Upload => Operation::Upload { name, new: false },
        };
        let missing = self.stored(machine).is_none();
        let result = if self.machines[machine].old { self.run_old(machine, Some(choice)) } else { self.run(machine, operation, Break::None).map(drop) };
        let old = self.machines[machine].old;
        if old { self.forget_unseen(machine, missing); }
        if closed && choice == Choice::Upload {
            assert!(turned_away(&result), "machine {machine} hides that its settings are not sent, {result:?}");
            assert_eq!(clone_state(self, machine), "", "machine {machine} leaves something in the clone");
            return;
        }
        assert!(!turned_away(&result), "machine {machine} cannot take the snapshot, {result:?}");
        if result.is_ok() { self.rest(machine, true, true, None, true); }
        assert!(self.finish(machine, Break::None, result));
        if old { self.reached(machine); } else { self.settle(machine, false); }
    }

    fn save_as(&mut self, machine: usize, name: &str) {
        if self.machines[machine].closed { return; }
        if let Some(stored) = self.snapshots().get(name).map(|text| table(text)) {
            for section in self.selected(machine) {
                if let Some(loser) = stored.get(section).map(id) { self.live.remove(&loser); }
            }
        }
        self.run(machine, Operation::Upload { name: name.into(), new: false }, Break::None).unwrap();
    }

    fn load(&mut self, machine: usize, name: &str) {
        let Some(stored) = self.snapshots().get(name).map(|text| table(text)) else { return };
        self.lock(machine, false);
        for section in self.selected(machine).into_iter().filter(|&section| carried(&stored).contains(section)) {
            if let Some(loser) = self.section(machine, section) { self.live.remove(&loser); }
        }
        let before = self.own(machine);
        self.run(machine, Operation::Download(name.into()), Break::None).unwrap();
        let loaded = self.own(machine).into_iter().filter(|(section, own)| before[section] != *own);
        self.machines[machine].unsent.extend(loaded);
    }

    fn round(&mut self, random: &mut random::Random, machines: &[usize]) {
        for &machine in machines {
            if !self.sync(machine, false) {
                let choices = [Choice::Upload, Choice::Download];
                self.choose(machine, if self.stored(machine).is_none() { Choice::Upload } else { *random.pick(&choices) });
            }
        }
    }

    fn check(&self, step: &str) {
        let files = self.files();
        for id in &self.live {
            assert!(files.values().any(|text| text.contains(id.as_str())), "{step} lost {id}: {files:#?}");
        }
        let copies: Vec<_> = files.iter().filter(|(name, _)| name.contains(" (conflict 2")).map(|(_, text)| {
            let mut copy = table(text);
            let header = copy.remove("sync").unwrap();
            (copy.to_string(), header["parts"].to_string(), carried(&table(text)))
        }).collect();
        assert_eq!(copies.iter().collect::<BTreeSet<_>>().len(), copies.len(), "{step} saved the same copy again: {files:#?}");
    }
}

fn prove(random: &mut random::Random, world: &mut World, upgraded: &[usize], log: &str) {
    for &editor in upgraded {
        let name = world.machines[editor].prefs.name.clone();
        let peers: Vec<_> = upgraded.iter().copied().filter(|&peer| world.https() || world.machines[peer].prefs.name == name).collect();
        let gone = !world.strict && random.below(2) == 0;
        if gone { world.delete(&name); }
        let gone = world.stored(editor).is_none();
        let section = *random.pick(&world.selected(editor));
        world.edit(editor, section, gone || random.below(4) > 0);
        let expected = world.section(editor, section);
        let step = format!("{log}\n{editor} edits {section} at rest, snapshot deleted {gone}");
        if !world.sync(editor, false) {
            assert!(gone, "a question about a plain edit after{step}");
            world.choose(editor, Choice::Upload);
        }
        for &peer in peers.iter().chain(&peers) {
            if !world.sync(peer, false) {
                assert!(gone, "a question about a plain edit after{step}");
                world.choose(peer, Choice::Download);
            }
        }
        world.check(&step);
        let stored = world.stored(editor).unwrap_or_else(|| panic!("no snapshot after{step}\n{:#?}", world.files()));
        assert_eq!(agreed(&stored, section).0, expected, "the edit is not in the snapshot after{step}\n{:#?}", world.files());
        for &peer in &peers {
            for (section, own) in world.own(peer) { assert_eq!(own, agreed(&stored, section).0, "machine {peer} has another {section} after{step}\n{:#?}", world.files()); }
        }
    }
}

fn explore(random: &mut random::Random, backend: Backend, steps: usize) {
    let machines = 1 + random.below(3);
    let mut world = World::new(backend, machines);
    world.strict = random.below(4) == 0;
    let mut log = String::new();
    if !world.strict {
        let modern = random.below(2) == 0;
        for machine in 0..machines {
            let parts = *random.pick(&PART_SETS);
            world.configure(machine, |prefs| prefs.parts = parts.to_vec());
            world.machines[machine].old &= !modern;
            log += &format!("\n{machine} starts with {parts:?}, old {}", world.machines[machine].old);
        }
    }
    let choices = if world.strict { 14 } else { 30 };
    for _ in 0..steps {
        let machine = random.below(machines);
        let new = !world.machines[machine].old;
        let step = match random.below(choices) {
            0..=3 => {
                let ((_, section), keep) = (*random.pick(&EDITED), random.below(4) > 0);
                world.edit(machine, section, keep);
                format!("edit {section} {}", if keep { world.values } else { 0 })
            }
            4..=9 => {
                let stop = match random.below(12) { 0 if world.https() => Break::Lost, 1..=3 => Break::After(1 + random.below(24)), _ => Break::None };
                let done = world.sync_until(machine, stop);
                format!("sync, {}, done {done}", match stop { Break::None => "whole".into(), Break::Lost => "answer lost".into(), Break::After(checks) => format!("broken off at check {checks}") })
            }
            10 => {
                world.machines[machine].old = false;
                "upgrade".into()
            }
            11 | 12 => {
                let choice = *random.pick(&[Choice::Upload, Choice::Download]);
                world.choose(machine, choice);
                format!("choose {}", if choice == Choice::Upload { "upload" } else { "download" })
            }
            13 => {
                world.lock(machine, true);
                "settings file is read only".into()
            }
            14 | 15 => {
                let name = *random.pick(&NAMES);
                world.delete(name);
                format!("delete {name}")
            }
            16 | 17 => {
                let parts = *random.pick(&PART_SETS);
                world.configure(machine, |prefs| prefs.parts = parts.to_vec());
                format!("select {parts:?}")
            }
            18 if !world.https() => {
                let name = *random.pick(&NAMES[..2]);
                world.configure(machine, |prefs| prefs.name = name.into());
                format!("use the snapshot {name}")
            }
            19 | 20 if new && !world.https() => {
                let name = *random.pick(&NAMES);
                if name != world.machines[machine].prefs.name { world.save_as(machine, name); }
                format!("save as {name}")
            }
            21 if new && !world.https() => {
                let name = *random.pick(&NAMES);
                if name != world.machines[machine].prefs.name { world.load(machine, name); }
                format!("load {name}")
            }
            22 => {
                world.machines[machine].closed ^= true;
                world.refusing = true;
                format!("may not write {}", world.machines[machine].closed)
            }
            23..=26 if new && world.machines[machine].prefs.parts.len() > 1 => {
                let parts = world.machines[machine].prefs.parts.clone();
                let off = *random.pick(&parts);
                world.sync(machine, false);
                world.configure(machine, |prefs| prefs.parts.retain(|part| *part != off));
                let mut turn = format!("turn {off:?} off");
                for _ in 0..1 + random.below(3) {
                    let ((_, section), keep) = (*random.pick(&EDITED), random.below(4) > 0);
                    let machine = random.below(machines);
                    world.edit(machine, section, keep);
                    turn += &format!(", {machine} edits {section} {}", if keep { world.values } else { 0 });
                    if random.below(3) > 0 { turn += &format!(", done {}", world.sync(machine, false)); }
                }
                world.configure(machine, |prefs| prefs.parts = parts);
                format!("{turn}, on again, done {}", world.sync(machine, false))
            }
            27..=29 if new => {
                let (section, foreign, peer) = (random.pick(&EDITED).1, random.pick(&EDITED).1, random.below(machines));
                world.lock(machine, false);
                world.sync(machine, false);
                world.forget(machine);
                world.edit(machine, section, true);
                (world.machines[machine].closed, world.refusing) = (true, true);
                let joined = world.sync(machine, false);
                world.edit(peer, foreign, true);
                let sent = world.sync(peer, false);
                format!("loses its state, edits {section}, may not write, done {joined}, {peer} edits {foreign}, done {sent}, done {}", world.sync(machine, false))
            }
            _ => "rest".into(),
        };
        log += &format!("\n{machine} {step}");
        world.check(&log);
    }
    let all: Vec<_> = (0..machines).collect();
    let (old, upgraded): (Vec<_>, Vec<_>) = all.iter().copied().partition(|&machine| world.machines[machine].old);
    for &machine in &all { world.lock(machine, false); }
    world.reopen();
    let rounds = [("last edits of the previous version", &old), ("first round", &all), ("second round", &all), ("round after a snapshot was created anew", &all)];
    for (name, group) in rounds.into_iter().take(if world.deleted { 4 } else { 3 }) {
        world.round(random, group);
        world.check(&format!("{log}\n{name}"));
    }
    let settled = world.files();
    world.round(random, &all);
    assert_eq!(world.files(), settled, "the last round changed something after{log}");
    for (index, &first) in upgraded.iter().enumerate() {
        for &second in &upgraded[index + 1..] {
            if !world.https() && world.machines[first].prefs.name != world.machines[second].prefs.name || world.stored(first).is_none() { continue; }
            for section in world.selected(first).into_iter().filter(|section| world.selected(second).contains(section)) {
                assert_eq!(world.section(first, section), world.section(second, section), "machines {first} and {second} differ in {section} after{log}\n{:#?}", world.files());
            }
        }
    }
    prove(random, &mut world, &upgraded, &log);
}

#[test]
fn machines_sharing_a_folder_lose_nothing_and_agree() { random::rounds(15, |random| explore(random, Backend::Folder, 30)); }

#[test]
fn machines_sharing_an_https_address_lose_nothing_and_agree() { random::rounds(15, |random| explore(random, Backend::Https, 30)); }

#[test]
fn machines_sharing_a_repository_lose_nothing_and_agree() {
    if super::git_fixture().is_none() { return; }
    random::rounds(1, |random| explore(random, Backend::Git, 12));
}

#[test]
fn the_previous_version_in_the_model_writes_what_the_state_expects() {
    let mut world = World::new(Backend::Folder, 1);
    for (_, section) in EDITED { world.edit(0, section, true); }
    let text = world.text(0);
    assert_eq!(old_snapshot(&text, &PARTS, "", 0), sync::extract_at(&text, &PARTS, "", 0).unwrap());
}

#[test]
fn a_section_the_previous_version_never_took_survives_the_upgrade() {
    for backend in [Backend::Folder, Backend::Https] {
        for (case, own) in [("only the other machine has it", false), ("both have it", true)] {
            let mut world = World::new(backend, 2);
            world.edit(0, "profiles", true);
            world.edit(0, "snippets", true);
            world.machines[0].old = false;
            assert!(world.sync(0, false));
            world.sync(1, false);
            world.choose(1, Choice::Download);
            if own { world.edit(1, "snippets", true); }
            let values = [0, 1].map(|machine| world.section(machine, "snippets"));
            world.machines[1].old = false;
            let settled = world.sync(1, false);
            assert_eq!(settled, !(own && backend == Backend::Https), "{backend:?}: {case}");
            world.sync(0, false);
            world.check(case);
            assert_eq!(world.section(0, "snippets"), values[0], "{backend:?}: {case}");
            assert_eq!(world.section(1, "snippets"), values[usize::from(own && backend == Backend::Https)], "{backend:?}: {case}");
        }
    }
}

#[test]
fn a_section_left_out_by_the_previous_version_is_sent_again_after_its_upgrade() {
    for backend in [Backend::Folder, Backend::Https] {
        let mut world = World::new(backend, 2);
        world.edit(0, "profiles", true);
        world.edit(0, "snippets", true);
        world.machines[0].old = false;
        world.sync(0, false);
        world.choose(1, Choice::Download);
        world.edit(1, "profiles", true);
        assert!(world.sync(1, false) && !world.stored(0).unwrap().contains("snippets"));
        assert!(world.sync(0, false));
        world.machines[1].old = false;
        assert!(world.sync(1, false) && world.sync(0, false) && world.sync(1, false));
        world.check("upgrade");
        assert_eq!(world.section(0, "snippets").as_deref(), Some("value-2-"), "{backend:?}");
        assert_eq!(world.section(1, "snippets"), world.section(0, "snippets"), "{backend:?}");
    }
}

#[test]
fn a_kept_section_is_sent_before_the_other_machine_can_call_it_empty() {
    for backend in [Backend::Folder, Backend::Https] {
        let mut world = World::new(backend, 2);
        world.edit(0, "profiles", true);
        for machine in 0..2 {
            if !world.sync(machine, false) { world.choose(machine, Choice::Download); }
            world.machines[machine].old = false;
        }
        world.edit(0, "snippets", true);
        for _ in 0..2 {
            world.edit(1, "logging", true);
            assert!(world.sync(1, false) && world.sync(0, false) && world.sync(1, false));
            world.check("two edits in another section");
        }
        assert_eq!(world.section(0, "snippets").as_deref(), Some("value-2-"), "{backend:?}");
        assert_eq!(world.section(0, "logging"), world.section(1, "logging"), "{backend:?}");
        assert_eq!(world.section(1, "snippets"), world.section(0, "snippets"), "{backend:?}");
    }
}

fn upgraded(backend: Backend, machines: usize) -> World {
    let mut world = World::new(backend, machines);
    for machine in &mut world.machines { machine.old = false; }
    world
}

#[test]
fn machines_with_different_parts_share_one_snapshot_and_come_to_rest() {
    for backend in [Backend::Folder, Backend::Https] {
        let mut world = upgraded(backend, 2);
        world.configure(0, |prefs| prefs.parts = vec![Part::Shortcuts, Part::Terminal]);
        for (machine, section) in [(0, "macros"), (0, "terminal"), (1, "profiles"), (1, "snippets")] { world.edit(machine, section, true); }
        for machine in [0, 1, 0, 1] {
            if !world.sync(machine, false) { world.choose(machine, Choice::Download); }
        }
        let settled = world.files();
        for section in ["macros", "terminal", "profiles", "snippets"] { assert!(table(&world.stored(0).unwrap()).contains_key(section), "{backend:?}: {section}"); }
        for machine in [0, 1] { assert!(world.sync(machine, false)); }
        assert_eq!(world.files(), settled, "{backend:?}");
        world.edit(0, "terminal", true);
        assert!(world.sync(0, false) && world.sync(1, false));
        assert_eq!(world.section(1, "terminal"), world.section(0, "terminal"), "{backend:?}");
        assert!(world.section(1, "macros").is_none() && world.snapshots().len() == 1, "{backend:?}");
    }
}

#[test]
fn a_snapshot_created_anew_does_not_delete_what_its_author_never_saw() {
    for backend in [Backend::Folder, Backend::Https] {
        for old in [false, true] {
            let mut world = World::new(backend, 2);
            for machine in &mut world.machines { machine.old = old; }
            world.edit(0, "profiles", true);
            for machine in [0, 1] {
                if !world.sync(machine, false) { world.choose(machine, Choice::Download); }
                world.machines[machine].old = false;
            }
            world.edit(0, "groups", true);
            assert!(world.sync(0, false));
            world.delete(NAME);
            world.edit(1, "profiles", true);
            if !world.sync(1, false) { world.choose(1, Choice::Upload); }
            assert!(world.stored(1).is_some_and(|text| text.contains("value-3-")), "{backend:?}, begun by the previous version {old}");
            let settled = world.sync(0, false);
            assert_eq!(settled, backend == Backend::Folder);
            assert_eq!(world.section(0, "groups").as_deref(), Some("value-2-"), "{backend:?}, begun by the previous version {old}");
            world.check("recreated");
        }
    }
}

#[test]
fn profiles_the_previous_version_never_agreed_on_are_not_replaced_silently() {
    for backend in [Backend::Folder, Backend::Https] {
        let mut world = World::new(backend, 3);
        world.configure(2, |prefs| prefs.parts = vec![Part::Terminal]);
        world.edit(2, "terminal", true);
        assert!(world.sync(2, false));
        for machine in [0, 1] {
            world.edit(machine, "profiles", true);
            world.change(machine, |config| { config.insert("terminal".into(), value("terminal", "value-1-")); });
            if !world.sync(machine, false) { world.choose(machine, Choice::Download); }
            world.machines[machine].old = false;
        }
        assert!(world.sync(0, false));
        assert_eq!(world.sync(1, false), backend == Backend::Folder);
        world.check("upgraded");
    }
}

#[test]
fn a_legacy_download_does_not_authorize_replacing_a_section_while_writes_are_refused() {
    for backend in [Backend::Folder, Backend::Https] {
        let mut world = upgraded(backend, 2);
        world.put(NAME, old_snapshot("", &[Part::Profiles], "machine-9", 1));
        world.edit(0, "terminal", true);
        world.run_old(0, Some(Choice::Download)).unwrap();
        world.edit(1, "terminal", true);
        world.save_as(1, NAME);
        world.close(true);
        for _ in 0..3 {
            world.run(0, Operation::Automatic, Break::None).unwrap();
            assert_eq!(world.section(0, "terminal").as_deref(), Some("value-1-"), "{backend:?}");
            assert!(world.stored(0).unwrap().contains("value-2-"));
        }
        world.reopen();
        let result = world.run(0, Operation::Automatic, Break::None);
        if backend == Backend::Https {
            assert_eq!(result.err(), Some(Issue::HttpConflict(world.tag())));
        } else {
            let copy = result.unwrap().conflict.unwrap();
            assert!(world.snapshots()[&copy].contains("value-1-"));
        }
    }
}

#[test]
fn a_section_missing_from_a_snapshot_the_previous_version_created_anew_is_not_deleted_silently() {
    for backend in [Backend::Folder, Backend::Https] {
        let mut world = World::new(backend, 2);
        world.machines[1].old = false;
        world.sync(0, false);
        world.edit(1, "groups", true);
        if !world.sync(1, false) { world.choose(1, Choice::Upload); }
        world.delete(NAME);
        world.edit(0, "profiles", true);
        if !world.sync(0, false) { world.choose(0, Choice::Upload); }
        assert_eq!(world.sync(1, false), backend == Backend::Folder);
        world.check("recreated by the previous version");
    }
}

#[test]
fn a_copy_is_saved_once_while_the_settings_file_cannot_be_written() {
    let mut world = upgraded(Backend::Folder, 2);
    world.edit(0, "profiles", true);
    assert!(world.sync(0, false));
    for section in ["profiles", "snippets"] { world.edit(1, section, true); }
    world.lock(1, true);
    for _ in 0..3 { world.sync(1, false); }
    assert_eq!(world.snapshots().len(), 2);
}

#[test]
fn the_first_value_of_a_section_is_sent_after_the_snapshot_was_deleted() {
    for section in ["profiles", "snippets"] {
        let mut world = upgraded(Backend::Folder, 1);
        world.edit(0, "terminal", true);
        world.sync(0, false);
        world.delete(NAME);
        world.sync(0, false);
        assert_eq!(world.stored(0), None);
        world.edit(0, section, true);
        world.sync(0, false);
        assert!(world.stored(0).is_some_and(|text| text.contains("value-2-")), "{section}");
    }
}

#[test]
fn loading_another_snapshot_leaves_nothing_that_was_added_after_it() {
    for old in [false, true] {
        let mut world = World::new(Backend::Folder, 1);
        world.machines[0].old = old;
        world.edit(0, "profiles", true);
        world.sync(0, false);
        world.machines[0].old = false;
        world.save_as(0, "Work");
        for section in ["groups", "snippets"] { world.edit(0, section, true); }
        world.sync(0, false);
        world.load(0, "Work");
        assert_eq!(["profiles", "groups", "snippets"].map(|section| world.section(0, section).is_some()), [true, false, false], "begun by the previous version {old}");
    }
}

#[test]
fn an_edit_after_the_snapshot_was_deleted_creates_it_again() {
    for section in ["profiles", "snippets"] {
        let mut world = upgraded(Backend::Folder, 2);
        for own in ["profiles", "snippets"] { world.edit(0, own, true); }
        for machine in [0, 1] { world.sync(machine, false); }
        world.delete(NAME);
        for machine in [0, 1] { world.sync(machine, false); }
        assert_eq!(world.stored(0), None);
        world.edit(0, section, true);
        for machine in [0, 1] { world.sync(machine, false); }
        assert_eq!([0, 1].map(|machine| world.section(machine, section)), [0, 1].map(|_| Some("value-3-".to_owned())), "{section}");
        assert!(world.stored(0).unwrap().contains("value-3-"), "{section}");
    }
}

#[test]
fn a_part_turned_off_and_on_again_is_compared_with_what_was_agreed() {
    for backend in [Backend::Folder, Backend::Https] {
        for (own, other) in [(true, false), (false, true), (true, true)] {
            let case = format!("{backend:?}, own edit {own}, other edit {other}");
            let mut world = upgraded(backend, 2);
            for section in ["profiles", "groups", "terminal"] { world.edit(0, section, true); }
            for machine in [0, 1] {
                if !world.sync(machine, false) { world.choose(machine, Choice::Download); }
            }
            world.configure(0, |prefs| prefs.parts = vec![Part::Terminal]);
            world.edit(0, "terminal", true);
            assert!(world.sync(0, false) && world.sync(1, false), "{case}");
            if own { world.edit(0, "profiles", true); }
            if own { world.edit(0, "groups", false); }
            let mine = ["profiles", "groups"].map(|section| world.section(0, section));
            if other { world.edit(1, "profiles", true); }
            assert!(world.sync(1, false), "{case}");
            let theirs = ["profiles", "groups"].map(|section| world.section(1, section));
            world.configure(0, |prefs| prefs.parts = PARTS.to_vec());
            assert_eq!(world.sync(0, false), !(own && other && backend == Backend::Https), "{case}");
            world.check(&case);
            let expected = if own && (!other || backend == Backend::Https) { mine } else { theirs };
            assert_eq!(["profiles", "groups"].map(|section| world.section(0, section)), expected, "{case}");
            assert_eq!(world.snapshots().len(), if own && other && backend == Backend::Folder { 2 } else { 1 }, "{case}");
        }
    }
}

#[test]
fn a_refused_edit_is_reported_after_the_parts_change() {
    let mut world = upgraded(Backend::Https, 1);
    world.edit(0, "terminal", true);
    assert!(world.sync(0, false));
    world.close(true);
    world.edit(0, "quick-select", true);
    world.configure(0, |prefs| prefs.parts = vec![Part::Terminal]);
    for _ in 0..2 { assert_eq!(world.run(0, Operation::Automatic, Break::None).err(), Some(Issue::Http(405))); }
    world.run(0, Operation::Download(NAME.into()), Break::None).unwrap();
    for _ in 0..2 { assert_eq!(world.run(0, Operation::Automatic, Break::None).err(), None); }
    assert_eq!(world.section(0, "quick-select").as_deref(), Some("value-2-"));
    world.reopen();
    assert!(world.sync(0, false) && world.stored(0).unwrap().contains("value-2-"));
}

#[test]
fn a_waiting_section_is_not_asked_about_after_a_part_is_turned_off() {
    let mut world = upgraded(Backend::Https, 1);
    world.put(NAME, old_snapshot("", &PARTS, "machine-9", 1));
    world.edit(0, "profiles", true);
    assert!(!world.sync(0, false));
    world.close(true);
    world.run(0, Operation::Download(NAME.into()), Break::None).unwrap();
    for parts in [vec![Part::Profiles], PARTS.to_vec()] {
        world.configure(0, |prefs| prefs.parts = parts);
        for _ in 0..2 { assert_eq!(world.run(0, Operation::Automatic, Break::None).err(), None); }
    }
    world.reopen();
    assert!(world.sync(0, false) && world.stored(0).unwrap().contains("value-1-"));
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Obstacle { Lock, File, Server, Address }

impl Obstacle {
    fn set(self, world: &World, closed: bool) {
        let store = world.dir.0.join("store");
        match self {
            Self::Lock | Self::Server => world.shut(closed),
            Self::File => for path in [store.join("aster-sync/Shared.toml"), store.join("aster-sync")] { read_only(&path, closed); },
            Self::Address => {
                let address = if closed { store.join("missing") } else { store };
                git_ok(&world.machines[0].dir.join("sync-repo"), "config", ["config", "remote.origin.pushurl", &address.to_string_lossy()]).unwrap();
            }
        }
    }
}

fn receives_while_a_section_waits(backend: Backend, obstacle: Obstacle) {
    let mut world = upgraded(backend, 2);
    let head = |world: &World| {
        let root = world.machines[0].dir.join("sync-repo");
        let show = |args: &[&str]| String::from_utf8(git_ok(&root, "show", args).unwrap().stdout).unwrap();
        (show(&["rev-parse", "HEAD", "@{upstream}"]).lines().collect::<BTreeSet<_>>().len(), show(&["status", "--porcelain"]))
    };
    let state = |world: &World| fs::read_to_string(world.machines[0].dir.join("sync-state.json")).unwrap();
    let sync = |world: &World, machine| world.run(machine, Operation::Automatic, Break::None).map(drop);
    world.edit(1, "terminal", true);
    sync(&world, 1).unwrap();
    world.edit(0, "snippets", true);
    obstacle.set(&world, true);
    for number in 0..3 {
        if number > 0 {
            obstacle.set(&world, false);
            world.edit(1, "terminal", true);
            sync(&world, 1).unwrap();
            obstacle.set(&world, true);
        }
        assert_eq!(sync(&world, 0), Ok(()), "{obstacle:?}, change {number}");
        assert_eq!(world.section(0, "terminal"), world.section(1, "terminal"), "{obstacle:?}, change {number}");
        let refused = state(&world);
        assert!(refused.contains("\"refused\":true"), "{refused}");
        for _ in 0..2 { assert_eq!(sync(&world, 0), Ok(()), "{obstacle:?}, change {number}"); }
        assert_eq!(state(&world), refused, "{obstacle:?}, change {number}");
        if backend == Backend::Git { assert_eq!(head(&world), (1, String::new()), "{obstacle:?}, change {number}"); }
    }
    assert_eq!(world.section(0, "snippets").as_deref(), Some("value-2-"));
    world.reopen();
    obstacle.set(&world, false);
    sync(&world, 0).unwrap();
    assert!(world.stored(0).unwrap().contains("value-2-"), "{obstacle:?}");
    if backend == Backend::Git { assert_eq!(head(&world), (1, String::new()), "{obstacle:?}, sent"); }
    obstacle.set(&world, true);
    world.edit(0, "terminal", true);
    for _ in 0..2 { assert!(turned_away(&sync(&world, 0)), "{obstacle:?}: an edit"); }
    obstacle.set(&world, false);
    sync(&world, 0).unwrap();
    assert_eq!(agreed(&world.stored(0).unwrap(), "terminal").0, world.section(0, "terminal"), "{obstacle:?}: an edit");
}

#[test]
fn a_waiting_section_does_not_fail_every_pass_in_a_folder_that_cannot_be_written() {
    for obstacle in [Obstacle::Lock, Obstacle::File] { receives_while_a_section_waits(Backend::Folder, obstacle); }
}

#[test]
fn a_waiting_section_does_not_stop_a_machine_that_cannot_push() {
    if super::git_fixture().is_none() { return; }
    for obstacle in [Obstacle::Server, Obstacle::Address] { receives_while_a_section_waits(Backend::Git, obstacle); }
}

#[test]
fn an_interrupted_push_of_a_waiting_section_leaves_nothing_behind() {
    if super::git_fixture().is_none() { return; }
    let mut world = upgraded(Backend::Git, 2);
    world.edit(1, "terminal", true);
    world.run(1, Operation::Automatic, Break::None).unwrap();
    world.edit(0, "snippets", true);
    world.shut(true);
    for checks in (2..200).step_by(18) {
        let _ = world.run(0, Operation::Automatic, Break::After(checks));
        let _ = fs::remove_file(world.machines[0].dir.join("sync-state.json"));
        assert_eq!(world.run(0, Operation::Automatic, Break::None).err(), None, "interrupted at check {checks}");
        fs::remove_file(world.machines[0].dir.join("sync-state.json")).unwrap();
    }
}

fn restores_an_agreed_value_after_a_delivery_that_was_not_recorded(backend: Backend, moved_first: bool) {
    let mut world = upgraded(backend, 1);
    world.edit(0, "profiles", true);
    world.run(0, Operation::Automatic, Break::None).unwrap();
    let config = table(&world.text(0));
    let dir = world.machines[0].dir.clone();
    if moved_first { world.configure(0, |prefs| prefs.parts = vec![Part::Profiles]); }
    world.edit(0, "profiles", true);
    if backend == Backend::Https {
        let Machine { name, prefs, .. } = &world.machines[0];
        let offline = Cell::new(false);
        let result = exchange(&world.config(0), &Mutex::default(), name, prefs, Operation::Automatic, |method, _, body| {
            if method == "GET" && !offline.get() { return Ok((200, vec![("ETag".to_owned(), world.tag().unwrap())], world.stored(0).unwrap().into_bytes())); }
            if method == "PUT" { world.put(NAME, String::from_utf8(body.to_vec()).unwrap()); }
            offline.set(true);
            Err(Issue::Transport)
        });
        assert_eq!(result.err(), Some(Issue::Transport));
    } else {
        let state = dir.join("sync-state.json");
        let before = fs::read(&state).unwrap();
        world.run(0, Operation::Automatic, Break::None).unwrap();
        fs::rename(&state, dir.join("sync-pending.json")).unwrap();
        fs::write(&state, before).unwrap();
    }
    assert!(world.stored(0).unwrap().contains("value-2-"));
    world.change(0, |own| { own.insert("profiles".into(), config["profiles"].clone()); });
    if moved_first {
        world.configure(0, |prefs| prefs.parts = PARTS.to_vec());
    } else {
        world.configure(0, |prefs| prefs.parts = vec![Part::Profiles]);
        world.close(true);
        assert!(turned_away(&world.run(0, Operation::Automatic, Break::None)));
        world.close(false);
    }
    let report = world.run(0, Operation::Automatic, Break::None).unwrap();
    assert_eq!((report.conflict, world.section(0, "profiles").as_deref()), (None, Some("value-1-")), "{backend:?}, parts changed first {moved_first}");
    assert!(world.stored(0).unwrap().contains("value-1-"), "{backend:?}, parts changed first {moved_first}");
}

#[test]
fn a_value_returned_after_an_unrecorded_delivery_is_an_edit() {
    for backend in [Backend::Folder, Backend::Https] {
        for moved_first in [false, true] { restores_an_agreed_value_after_a_delivery_that_was_not_recorded(backend, moved_first); }
    }
}

fn an_edit_is_sent_within_the_hour(backend: Backend, obstacle: Obstacle, section: &'static str) {
    let mut world = upgraded(backend, 2);
    let sync = |world: &World, machine| world.run(machine, Operation::Automatic, Break::None).map(drop);
    world.edit(1, "terminal", true);
    sync(&world, 1).unwrap();
    world.edit(0, "snippets", true);
    obstacle.set(&world, true);
    sync(&world, 0).unwrap();
    obstacle.set(&world, false);
    sync(&world, 0).unwrap();
    assert!(!world.stored(0).unwrap().contains("value-2-"), "{obstacle:?}, {section}: the hour has not passed");
    world.edit(0, section, true);
    sync(&world, 0).unwrap();
    let stored = world.stored(0).unwrap();
    for section in [section, "snippets"] { assert_eq!(agreed(&stored, section).0, world.section(0, section), "{obstacle:?}, {section}"); }
}

#[test]
fn an_edit_does_not_wait_for_the_hour_of_a_refused_section() {
    for section in ["terminal", "snippets", "logging"] {
        an_edit_is_sent_within_the_hour(Backend::Folder, Obstacle::Lock, section);
        if super::git_fixture().is_some() { an_edit_is_sent_within_the_hour(Backend::Git, Obstacle::Address, section); }
    }
}

fn clone_state(world: &World, machine: usize) -> String {
    if world.backend != Backend::Git { return String::new(); }
    let root = world.machines[machine].dir.join("sync-repo");
    if !root.exists() { return String::new(); }
    let show = |args: &[&str]| String::from_utf8(git_ok(&root, "show", args).unwrap().stdout).unwrap();
    show(&["log", "--branches", "--not", "--remotes", "--format=%H"]) + &show(&["status", "--porcelain"])
}

fn closed_backends() -> Vec<Backend> {
    let git = super::git_fixture().is_some().then_some(Backend::Git);
    [Backend::Folder, Backend::Https].into_iter().chain(git).collect()
}

fn pass_quietly(world: &World, machine: usize, case: &str) {
    for number in 0..2 {
        assert_eq!(world.run(machine, Operation::Automatic, Break::None).err(), None, "{case}, pass {number}");
        assert_eq!(clone_state(world, machine), "", "{case}, pass {number}");
    }
}

fn publish(world: &mut World, sections: &[&'static str]) {
    world.machines[0].closed = true;
    for section in sections { world.edit(1, section, true); }
    world.run(1, Operation::Automatic, Break::None).unwrap();
}

fn reader_with_its_own_snippets(backend: Backend) -> World {
    let mut world = upgraded(backend, 2);
    publish(&mut world, &["terminal"]);
    world.run(0, Operation::Download(NAME.into()), Break::None).unwrap();
    world.edit(0, "snippets", true);
    world.run(0, Operation::Download(NAME.into()), Break::None).unwrap();
    pass_quietly(&world, 0, "at rest");
    world
}

#[test]
fn a_disputed_section_waits_while_the_store_refuses_writes() {
    for backend in closed_backends() {
        let mut world = reader_with_its_own_snippets(backend);
        let own = world.section(0, "snippets");
        for sections in [&["terminal", "snippets"][..], &["terminal"], &["terminal", "snippets"]] {
            publish(&mut world, sections);
            let case = format!("{backend:?}, the other machine sends {sections:?}");
            pass_quietly(&world, 0, &case);
            assert_eq!((world.section(0, "terminal"), world.section(0, "snippets")), (world.section(1, "terminal"), own.clone()), "{case}");
            assert_eq!(world.snapshots().len(), 1, "{case}");
        }
        world.reopen();
        let result = world.run(0, Operation::Automatic, Break::None);
        if backend == Backend::Https {
            assert!(matches!(result, Err(Issue::HttpConflict(_))), "{backend:?}");
            assert_eq!(world.section(0, "snippets"), own);
        } else {
            assert!(result.unwrap().conflict.is_some(), "{backend:?}");
            assert_eq!(world.section(0, "snippets"), world.section(1, "snippets"));
            assert!(world.snapshots().values().any(|text| text.contains(own.as_deref().unwrap())), "{backend:?}");
        }
    }
}

#[test]
fn a_deleted_snapshot_is_not_an_error_while_the_store_refuses_writes() {
    for backend in closed_backends() {
        let mut world = reader_with_its_own_snippets(backend);
        let own = world.section(0, "snippets");
        world.delete(NAME);
        pass_quietly(&world, 0, &format!("{backend:?}, deleted"));
        world.edit(1, "terminal", true);
        if world.run(1, Operation::Automatic, Break::None).is_err() { world.run(1, Operation::KeepLocal(None), Break::None).unwrap(); }
        pass_quietly(&world, 0, &format!("{backend:?}, created anew"));
        assert_eq!((world.section(0, "terminal"), world.section(0, "snippets")), (world.section(1, "terminal"), own.clone()), "{backend:?}");
        world.delete(NAME);
        pass_quietly(&world, 0, &format!("{backend:?}, deleted again"));
        world.reopen();
        let result = world.run(0, Operation::Automatic, Break::None).map(drop);
        assert_eq!(result, if backend == Backend::Https { Err(Issue::HttpConflict(None)) } else { Ok(()) }, "{backend:?}");
        if result.is_err() { world.run(0, Operation::KeepLocal(None), Break::None).unwrap(); }
        assert_eq!(agreed(&world.stored(0).unwrap(), "snippets").0, own, "{backend:?}");
    }
}

#[test]
fn an_edit_that_was_refused_and_taken_back_leaves_nothing_behind() {
    for backend in closed_backends() {
        let mut world = reader_with_its_own_snippets(backend);
        let before = table(&world.text(0));
        world.edit(0, "terminal", true);
        for _ in 0..2 { assert!(turned_away(&world.run(0, Operation::Automatic, Break::None)), "{backend:?}"); }
        world.change(0, |own| { own.insert("terminal".into(), before["terminal"].clone()); });
        pass_quietly(&world, 0, &format!("{backend:?}, taken back"));
        publish(&mut world, &["terminal"]);
        pass_quietly(&world, 0, &format!("{backend:?}, the other machine goes on"));
        assert_eq!(world.section(0, "terminal"), world.section(1, "terminal"), "{backend:?}");
    }
}

fn deliver_without_an_answer(world: &World, machine: usize) {
    if world.https() {
        let Machine { name, prefs, .. } = &world.machines[machine];
        exchange(&world.config(machine), &Mutex::default(), name, prefs, Operation::Automatic, |method, _, body| {
            if method == "PUT" {
                world.put(NAME, String::from_utf8(body.to_vec()).unwrap());
                return Ok((403, vec![], vec![]));
            }
            Ok((200, vec![("ETag".to_owned(), world.tag().unwrap())], world.stored(machine).unwrap().into_bytes()))
        }).unwrap();
    } else {
        let root = world.machines[machine].dir.join("sync-repo");
        let store = world.dir.0.join("store");
        for address in [&store, &store.join("missing")] { git_ok(&root, "config", ["config", "--add", "remote.origin.pushurl", &address.to_string_lossy()]).unwrap(); }
        world.run(machine, Operation::Automatic, Break::None).unwrap();
        git_ok(&root, "config", ["config", "--unset-all", "remote.origin.pushurl"]).unwrap();
    }
}

#[test]
fn a_waiting_section_edited_after_a_delivery_without_an_answer_stays_edited() {
    for backend in closed_backends().into_iter().filter(|backend| *backend != Backend::Folder) {
        let mut world = reader_with_its_own_snippets(backend);
        world.reopen();
        deliver_without_an_answer(&world, 0);
        assert!(world.stored(0).unwrap().contains(&world.section(0, "snippets").unwrap()), "{backend:?}");
        world.edit(0, "snippets", true);
        let edited = world.section(0, "snippets");
        let report = world.run(0, Operation::Automatic, Break::None).unwrap();
        assert_eq!((report.conflict, world.section(0, "snippets")), (None, edited.clone()), "{backend:?}");
        assert_eq!(agreed(&world.stored(0).unwrap(), "snippets").0, edited, "{backend:?}");
    }
}

#[test]
fn a_store_that_refuses_the_first_snapshot_is_an_error_until_it_takes_it() {
    for backend in closed_backends() {
        let mut world = upgraded(backend, 1);
        world.edit(0, "terminal", true);
        world.close(true);
        for _ in 0..2 {
            assert!(turned_away(&world.run(0, Operation::Automatic, Break::None)), "{backend:?}");
            assert_eq!(clone_state(&world, 0), "", "{backend:?}");
        }
        world.close(false);
        world.run(0, Operation::Automatic, Break::None).unwrap();
        assert_eq!(agreed(&world.stored(0).unwrap(), "terminal").0, world.section(0, "terminal"), "{backend:?}");
    }
}

#[test]
fn a_settings_folder_that_cannot_be_written_is_not_a_store_that_refuses() {
    let mut world = reader_with_its_own_snippets(Backend::Folder);
    world.reopen();
    let pending = world.machines[0].dir.join("sync-pending.json");
    let _ = fs::remove_file(&pending);
    fs::create_dir(&pending).unwrap();
    assert!(world.run(0, Operation::Automatic, Break::None).is_err());
}

#[test]
fn edits_made_before_the_parts_changed_are_not_hidden_after_an_upgrade() {
    for backend in [Backend::Folder, Backend::Https] {
        let mut world = World::new(backend, 1);
        world.sync(0, false);
        world.edit(0, "terminal", true);
        world.delete(NAME);
        world.machines[0].old = false;
        world.configure(0, |prefs| prefs.parts = vec![Part::Terminal]);
        world.close(true);
        for _ in 0..2 { assert!(turned_away(&world.run(0, Operation::Automatic, Break::None)), "{backend:?}"); }
    }
}

#[test]
fn an_edit_is_shown_after_a_deleted_snapshot_was_refused_with_other_parts() {
    for backend in closed_backends() {
        let mut world = upgraded(backend, 1);
        world.configure(0, |prefs| prefs.parts = vec![Part::Shortcuts]);
        world.edit(0, "macros", true);
        world.run(0, Operation::Automatic, Break::None).unwrap();
        world.delete(NAME);
        world.close(true);
        world.edit(0, "snippets", true);
        world.configure(0, |prefs| prefs.parts = vec![Part::Shortcuts, Part::Terminal]);
        pass_quietly(&world, 0, &format!("{backend:?}, a part turned on"));
        world.edit(0, "snippets", true);
        for _ in 0..2 { assert!(turned_away(&world.run(0, Operation::Automatic, Break::None)), "{backend:?}"); }
    }
}
