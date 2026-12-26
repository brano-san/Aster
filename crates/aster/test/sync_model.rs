use super::{git_ok, set_identity, TempDir};
use crate::sync::{baseline_target, fingerprint, perform, Store};
use crate::https_sync::exchange;
use aster_core::sync::{self, Backend, Direction, Issue, Operation, Part, Preferences, Report};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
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
    met_as: (String, Vec<Part>),
}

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
            Machine { name, dir, prefs: prefs.clone(), old: backend != Backend::Git, met: BTreeSet::new(), met_as: Default::default() }
        }).collect();
        Self { dir, backend, web: RefCell::default(), version: Cell::default(), machines, values: 0, live: BTreeSet::new(), strict: true, deleted: false, anew: BTreeSet::new() }
    }

    fn https(&self) -> bool { self.backend == Backend::Https }

    fn config(&self, machine: usize) -> PathBuf { self.machines[machine].dir.join("config.toml") }

    fn text(&self, machine: usize) -> String { fs::read_to_string(self.config(machine)).unwrap() }

    fn section(&self, machine: usize, section: &str) -> Option<String> { table(&self.text(machine)).get(section).map(id) }

    fn selected(&self, machine: usize) -> Vec<&'static str> {
        EDITED.iter().filter(|(part, _)| self.machines[machine].prefs.parts.contains(part)).map(|(_, section)| *section).collect()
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
        let mut permissions = fs::metadata(self.config(machine)).unwrap().permissions();
        permissions.set_readonly(locked);
        fs::set_permissions(self.config(machine), permissions).unwrap();
    }

    fn locked(&self, machine: usize) -> bool { fs::metadata(self.config(machine)).unwrap().permissions().readonly() }

    fn edit(&mut self, machine: usize, section: &str, keep: bool) {
        if let Some(old) = self.section(machine, section) { self.live.remove(&old); }
        let added = keep.then(|| {
            self.values += 1;
            format!("value-{}-", self.values)
        });
        self.change(machine, |config| {
            config.remove(section);
            if let Some(id) = &added { config.insert(section.into(), value(section, id)); }
        });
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
            for section in self.machines[other].met.clone() {
                let (mine, theirs) = (self.section(other, section), stored.get(section).map(id));
                if let Some(mine) = mine.filter(|mine| theirs.is_some_and(|theirs| theirs != *mine)) { self.live.remove(&mine); }
            }
        }
    }

    fn run(&self, machine: usize, operation: Operation, stop: Break) -> Result<Report, Issue> {
        let busy = Issue::from(std::io::Error::from(std::io::ErrorKind::TimedOut));
        let left = Cell::new(if let Break::After(checks) = stop { checks } else { usize::MAX });
        let stopped = move || { left.set(left.get().saturating_sub(1)); left.get() == 0 };
        crate::command_output::within(Duration::from_secs(300), stopped, || loop {
            let result = self.attempt(machine, operation.clone(), stop == Break::Lost);
            if result.as_ref().err() != Some(&busy) { return result; }
        })
    }

    fn attempt(&self, machine: usize, operation: Operation, lost: bool) -> Result<Report, Issue> {
        let Machine { name, prefs, .. } = &self.machines[machine];
        let path = self.config(machine);
        if !self.https() { return perform(&path, &Mutex::default(), name, prefs, operation); }
        exchange(&path, &Mutex::default(), name, prefs, operation, |method, headers, body| {
            let fields = |tag: Option<String>| tag.map(|tag| ("ETag".to_owned(), tag)).into_iter().collect();
            if method == "GET" { return Ok(self.stored(machine).map_or((404, vec![], vec![]), |text| (200, fields(self.tag()), text.into_bytes()))); }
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
            Direction::Upload => self.put(&prefs.name, old_snapshot(&local, &prefs.parts, name, 1)),
            Direction::Conflict if self.https() => return Err(Issue::HttpConflict(self.tag())),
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
            Err(_) if stop != Break::None || self.locked(machine) => {}
            result => {
                result.unwrap();
                self.machines[machine].met.clear();
            }
        }
        let stored = self.stored(machine).map(|text| table(&text)).unwrap_or_default();
        let carried = if stored.is_empty() { BTreeSet::new() } else { carried(&stored) };
        let old = self.machines[machine].old;
        let met = self.selected(machine).into_iter().filter(|&section| if old { OLD_SECTIONS.iter().any(|(_, key)| *key == section) } else {
            carried.contains(section) && stored.get(section).map(id) == self.section(machine, section)
        }).collect();
        let machine = &mut self.machines[machine];
        let met_as = (machine.prefs.name.clone(), machine.prefs.parts.clone());
        if machine.met_as != met_as { machine.met.clear(); }
        machine.met.extend::<BTreeSet<_>>(met);
        machine.met_as = met_as;
        true
    }

    fn sync(&mut self, machine: usize, lost: bool) -> bool { self.sync_until(machine, if lost { Break::Lost } else { Break::None }) }

    fn sync_until(&mut self, machine: usize, stop: Break) -> bool {
        if !self.machines[machine].old {
            let result = self.run(machine, Operation::Automatic, stop).map(drop);
            return self.finish(machine, stop, result);
        }
        self.lock(machine, false);
        let missing = self.stored(machine).is_none();
        let result = self.run_old(machine, None);
        self.forget_unseen(machine, missing);
        self.finish(machine, Break::None, result)
    }

    fn choose(&mut self, machine: usize, choice: Choice) {
        self.lock(machine, false);
        let stored = self.stored(machine).map(|text| table(&text));
        if stored.is_none() && choice == Choice::Download { return; }
        if let Some(stored) = stored {
            let carried = carried(&stored);
            for section in self.selected(machine) {
                let (mine, theirs) = (self.section(machine, section), stored.get(section).map(id));
                let (loser, winner) = if choice == Choice::Upload { (theirs, mine) } else { (mine, theirs) };
                let Machine { old, met, met_as, prefs, .. } = &self.machines[machine];
                let met = met_as == &(prefs.name.clone(), prefs.parts.clone()) && met.contains(section);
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
        if self.machines[machine].old { self.forget_unseen(machine, missing); }
        assert!(self.finish(machine, Break::None, result));
    }

    fn save_as(&mut self, machine: usize, name: &str) {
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
        self.run(machine, Operation::Download(name.into()), Break::None).unwrap();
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

fn explore(random: &mut random::Random, backend: Backend, steps: usize) {
    let machines = 2 + random.below(2);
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
    let choices = if world.strict { 14 } else { 22 };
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
            _ => "rest".into(),
        };
        log += &format!("\n{machine} {step}");
        world.check(&log);
    }
    let all: Vec<_> = (0..machines).collect();
    let (old, upgraded): (Vec<_>, Vec<_>) = all.iter().copied().partition(|&machine| world.machines[machine].old);
    for &machine in &all { world.lock(machine, false); }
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
