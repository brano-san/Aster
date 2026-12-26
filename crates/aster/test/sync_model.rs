use super::TempDir;
use crate::sync::{baseline_target, fingerprint, perform, Store};
use crate::https_sync::exchange;
use aster_core::sync::{self, Backend, Direction, Issue, Operation, Part, Preferences, Report};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use toml::{Table, Value};

#[path = "../../aster-vt/test/random.rs"]
mod random;

const NAME: &str = "Shared";
const URL: &str = "https://sync.example/config";
const PARTS: [Part; 2] = [Part::Profiles, Part::Terminal];
const OLD_SECTIONS: [&str; 9] = ["profiles", "hidden-profiles", "builtin-profiles", "groups", "profile-defaults", "terminal", "ssh", "panes", "mouse"];
const EDITED: [&str; 5] = ["profiles", "groups", "snippets", "quick-select", "logging"];

struct Machine {
    name: String,
    dir: PathBuf,
    old: bool,
    met: BTreeSet<&'static str>,
}

struct World {
    dir: TempDir,
    prefs: Preferences,
    web: RefCell<Option<(String, u32)>>,
    machines: Vec<Machine>,
    values: usize,
    live: BTreeSet<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Choice { Upload, Download }

fn value(section: &str, id: &str) -> Value {
    let text = match section {
        "profiles" | "groups" => format!("v = [{{ id = '{id}', name = '{id}' }}]"),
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

fn old_snapshot(text: &str, machine: &str, saved: u32) -> String {
    let mut snapshot: Table = table(text).into_iter().filter(|(key, _)| OLD_SECTIONS.contains(&key.as_str())).collect();
    let header = Table::from_iter([("machine", Value::from(machine)), ("saved", saved.into()), ("schema", sync::metadata(&sync::extract("", &[])).unwrap().schema.into()),
        ("parts", Value::try_from(PARTS).unwrap())].map(|(key, value)| (key.to_owned(), value)));
    snapshot.insert("sync".into(), Value::Table(header));
    toml::to_string_pretty(&snapshot).unwrap()
}

fn old_merge(text: &str, remote: &str) -> String {
    let (mut local, mut remote) = (table(text), table(remote));
    for key in OLD_SECTIONS {
        local.remove(key);
        if let Some(value) = remote.remove(key) { local.insert(key.into(), value); }
    }
    toml::to_string_pretty(&local).unwrap()
}

impl World {
    fn new(backend: Backend, machines: usize) -> Self {
        let dir = TempDir::new();
        let store = dir.0.join("store");
        fs::create_dir(&store).unwrap();
        let prefs = Preferences { backend, folder: store.to_string_lossy().into_owned(), url: URL.into(), name: NAME.into(), parts: PARTS.to_vec(), automatic: true, ..Default::default() };
        let config = aster_core::config::Config { sync: prefs.clone(), ..Default::default() }.to_text();
        let machines = (0..machines).map(|number| {
            let name = format!("machine-{number}");
            let dir = dir.0.join(&name);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("config.toml"), &config).unwrap();
            Machine { name, dir, old: true, met: BTreeSet::new() }
        }).collect();
        Self { dir, prefs, web: RefCell::default(), machines, values: 0, live: BTreeSet::new() }
    }

    fn https(&self) -> bool { self.prefs.backend == Backend::Https }

    fn text(&self, machine: usize) -> String { fs::read_to_string(self.machines[machine].dir.join("config.toml")).unwrap() }

    fn section(&self, machine: usize, section: &str) -> Option<String> { table(&self.text(machine)).get(section).map(id) }

    fn stored(&self) -> Option<String> {
        if self.https() { return self.web.borrow().as_ref().map(|(text, _)| text.clone()); }
        Store::folder(&self.dir.0.join("store")).unwrap().read(NAME).unwrap()
    }

    fn put(&self, text: String) {
        if self.https() {
            let mut web = self.web.borrow_mut();
            let version = web.as_ref().map_or(1, |(_, version)| version + 1);
            *web = Some((text, version));
        } else {
            Store::folder(&self.dir.0.join("store")).unwrap().write(NAME, &text, false, "old").unwrap();
        }
    }

    fn tag(&self) -> Option<String> { self.web.borrow().as_ref().map(|(_, version)| format!("\"{version}\"")) }

    fn files(&self) -> BTreeMap<String, String> {
        let mut files: BTreeMap<_, _> = (0..self.machines.len()).map(|number| (self.machines[number].name.clone(), self.text(number))).collect();
        files.extend(self.stored().map(|text| (NAME.to_owned(), text)));
        if !self.https() {
            let store = Store::folder(&self.dir.0.join("store")).unwrap();
            files.extend(store.list().unwrap().into_iter().map(|entry| { let text = store.read(&entry.name).unwrap().unwrap(); (entry.name, text) }));
        }
        files
    }

    fn carried(&self) -> BTreeSet<String> {
        let Some(text) = self.stored() else { return BTreeSet::new() };
        match table(&text)["sync"].get("sections") {
            Some(sections) => sections.as_table().unwrap().keys().cloned().collect(),
            None => OLD_SECTIONS.map(str::to_owned).into(),
        }
    }

    fn edit(&mut self, machine: usize, section: &str, keep: bool) {
        let mut config = table(&self.text(machine));
        if let Some(old) = config.remove(section) { self.live.remove(&id(&old)); }
        if keep {
            self.values += 1;
            let id = format!("value-{}-", self.values);
            config.insert(section.into(), value(section, &id));
            self.live.insert(id);
        }
        fs::write(self.machines[machine].dir.join("config.toml"), toml::to_string_pretty(&config).unwrap()).unwrap();
    }

    fn run(&self, machine: usize, operation: Operation, lost: bool) -> Result<Report, Issue> {
        let busy = Issue::from(std::io::Error::from(std::io::ErrorKind::TimedOut));
        loop {
            let result = self.attempt(machine, operation.clone(), lost);
            if result.as_ref().err() != Some(&busy) { return result; }
        }
    }

    fn attempt(&self, machine: usize, operation: Operation, lost: bool) -> Result<Report, Issue> {
        let Machine { name, dir, .. } = &self.machines[machine];
        let path = dir.join("config.toml");
        if !self.https() { return perform(&path, &Mutex::default(), name, &self.prefs, operation); }
        exchange(&path, &Mutex::default(), name, &self.prefs, operation, |method, headers, body| {
            let fields = |tag: Option<String>| tag.map(|tag| ("ETag".to_owned(), tag)).into_iter().collect();
            if method == "GET" { return Ok(self.stored().map_or((404, vec![], vec![]), |text| (200, fields(self.tag()), text.into_bytes()))); }
            if headers.iter().find(|(name, _)| name == "If-Match").map(|(_, value)| value.clone()) != self.tag() { return Ok((412, vec![], vec![])); }
            self.put(String::from_utf8(body.to_vec()).unwrap());
            if lost { return Err(Issue::Transport); }
            Ok((200, fields(self.tag()), vec![]))
        })
    }

    fn run_old(&self, machine: usize, choice: Option<Choice>) -> Result<(), Issue> {
        let Machine { name, dir, .. } = &self.machines[machine];
        let state = dir.join(if self.https() { format!("sync-https-{}.json", hex(URL)) } else { "sync-state.json".into() });
        let base: Option<serde_json::Value> = fs::read_to_string(&state).ok().map(|text| serde_json::from_str(&text).unwrap());
        let local = self.text(machine);
        let remote = self.stored();
        let mark = |text: &str| {
            let text = old_snapshot(text, "", 0);
            if self.https() { hex(&text).into() } else { serde_json::Value::from(fingerprint(text)) }
        };
        let remote_mark = || if self.https() { self.tag().into() } else { serde_json::Value::from(self.stored().map(fingerprint)) };
        let differs = remote.as_ref().is_none_or(|remote| mark(&old_merge(&local, remote)) != mark(&local));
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
            Direction::Upload => self.put(old_snapshot(&local, name, 1)),
            Direction::Conflict if self.https() => return Err(Issue::HttpConflict(self.tag())),
            Direction::Download | Direction::Conflict => {
                if direction == Direction::Conflict {
                    let store = Store::folder(&self.dir.0.join("store")).unwrap();
                    let copy = format!("{NAME} (conflict {name} {})", store.list().unwrap().len());
                    store.write(&copy, &old_snapshot(&local, name, 1), true, name).unwrap();
                }
                fs::write(dir.join("config.toml"), old_merge(&local, &remote.unwrap())).unwrap();
            }
        }
        let local = mark(&self.text(machine));
        let base = if self.https() {
            let target = hex(&serde_json::json!([self.prefs.backend, self.prefs.url, self.prefs.name, self.prefs.parts]).to_string());
            serde_json::json!({ "tag": remote_mark(), "local": local, "target": target, "saved": 1 })
        } else {
            serde_json::json!({ "target": baseline_target(&self.prefs, NAME), "local": local, "remote": remote_mark(), "saved": 1 })
        };
        fs::write(&state, base.to_string()).unwrap();
        Ok(())
    }

    fn finish(&mut self, machine: usize, result: Result<(), Issue>) -> bool {
        match result {
            Err(Issue::HttpConflict(_)) if self.https() => return false,
            Err(Issue::Transport) if self.https() => return true,
            result => result.unwrap(),
        }
        let carried = self.carried();
        let stored = self.stored().map(|text| table(&text)).unwrap_or_default();
        let old = self.machines[machine].old;
        let met = EDITED.into_iter().filter(|&section| if old { OLD_SECTIONS.contains(&section) } else {
            carried.contains(section) && stored.get(section).map(id) == self.section(machine, section)
        }).collect();
        self.machines[machine].met = met;
        true
    }

    fn sync(&mut self, machine: usize, lost: bool) -> bool {
        let result = if self.machines[machine].old { self.run_old(machine, None) } else { self.run(machine, Operation::Automatic, lost).map(drop) };
        self.finish(machine, result)
    }

    fn choose(&mut self, machine: usize, choice: Choice) {
        let Some(stored) = self.stored().map(|text| table(&text)) else { return };
        let carried = self.carried();
        for section in EDITED {
            let (mine, theirs) = (self.section(machine, section), stored.get(section).map(id));
            let (loser, winner) = if choice == Choice::Upload { (theirs, mine) } else { (mine, theirs) };
            let Machine { old, met, .. } = &self.machines[machine];
            let decided = if *old { OLD_SECTIONS.contains(&section) } else { carried.contains(section) && (winner.is_some() || met.contains(section)) };
            if let Some(loser) = loser.filter(|_| decided) {
                if Some(&loser) != winner.as_ref() { self.live.remove(&loser); }
            }
        }
        let operation = match choice {
            Choice::Download => Operation::Download(NAME.into()),
            Choice::Upload if self.https() => Operation::KeepLocal(self.tag()),
            Choice::Upload => Operation::Upload { name: NAME.into(), new: false },
        };
        let result = if self.machines[machine].old { self.run_old(machine, Some(choice)) } else { self.run(machine, operation, false).map(drop) };
        assert!(self.finish(machine, result));
    }

    fn round(&mut self, random: &mut random::Random, machines: &[usize]) {
        for &machine in machines {
            if !self.sync(machine, false) { self.choose(machine, *random.pick(&[Choice::Upload, Choice::Download])); }
        }
    }

    fn check(&self, step: &str) {
        let files = self.files();
        for id in &self.live {
            assert!(files.values().any(|text| text.contains(id.as_str())), "{step} lost {id}: {files:#?}");
        }
    }
}

fn explore(random: &mut random::Random, backend: Backend) {
    let machines = 2 + random.below(2);
    let mut world = World::new(backend, machines);
    let mut steps = String::new();
    for _ in 0..30 {
        let machine = random.below(machines);
        let step = match random.below(12) {
            0..=3 => {
                let (section, keep) = (*random.pick(&EDITED), random.below(4) > 0);
                world.edit(machine, section, keep);
                format!("edit {section} {}", if keep { world.values } else { 0 })
            }
            4..=9 => {
                let lost = random.below(8) == 0;
                let done = world.sync(machine, lost);
                format!("sync, lost {lost}, done {done}")
            }
            10 => {
                world.machines[machine].old = false;
                "upgrade".into()
            }
            _ => {
                let choice = *random.pick(&[Choice::Upload, Choice::Download]);
                world.choose(machine, choice);
                format!("choose {}", if choice == Choice::Upload { "upload" } else { "download" })
            }
        };
        steps += &format!("\n{machine} {step}");
        world.check(&steps);
    }
    let all: Vec<_> = (0..machines).collect();
    let (old, upgraded): (Vec<_>, Vec<_>) = all.iter().copied().partition(|&machine| world.machines[machine].old);
    for (name, group) in [("last edits of the previous version", &old), ("first round", &all), ("second round", &all)] {
        world.round(random, group);
        world.check(&format!("{steps}\n{name}"));
    }
    let state = |machine: usize| EDITED.map(|section| world.section(machine, section));
    for pair in upgraded.windows(2) { assert_eq!(state(pair[0]), state(pair[1]), "machines {pair:?} differ after{steps}\n{:#?}", world.files()); }
    let settled = world.files();
    world.round(random, &all);
    assert_eq!(world.files(), settled, "the third round changed something after{steps}");
}

#[test]
fn machines_sharing_a_folder_lose_nothing_and_agree() { random::rounds(15, |random| explore(random, Backend::Folder)); }

#[test]
fn machines_sharing_an_https_address_lose_nothing_and_agree() { random::rounds(15, |random| explore(random, Backend::Https)); }

#[test]
fn the_previous_version_in_the_model_writes_what_the_state_expects() {
    let mut world = World::new(Backend::Folder, 1);
    for section in EDITED { world.edit(0, section, true); }
    let text = world.text(0);
    assert_eq!(old_snapshot(&text, "", 0), sync::extract_covered(&text, &PARTS, None).unwrap());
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
        assert!(world.sync(1, false) && !world.stored().unwrap().contains("snippets"));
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
