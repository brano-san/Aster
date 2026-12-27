use super::*;

const LOCAL: &str = r#"version = 1
[appearance]
opacity = 0.8
background-image = 'C:\local.png'
[window]
x = 25
width = 900
tab-index = true
[terminal]
scrollback-lines = 500
[ssh]
agent-pipe = 'machine pipe'
[hotkeys]
copy = ["Ctrl-C"]
[sync]
backend = "folder"
folder = "private folder"
[updates]
check-automatically = false
portable-path = "private path"
"#;

#[test]
fn extract_includes_only_selected_shareable_settings() {
    let text = extract_at(LOCAL, &[Part::Appearance, Part::Shortcuts], "desk", 101).unwrap();
    let table = text.parse::<toml::Table>().unwrap();
    assert_eq!(metadata(&text).unwrap(), Metadata { machine: "desk".into(), saved: 101, schema: CURRENT });
    assert_eq!(table["appearance"]["opacity"].as_float(), Some(0.8));
    assert!(table["appearance"].get("background-image").is_none());
    assert_eq!(table["window"]["tab-index"].as_bool(), Some(true));
    assert!(table["window"].get("width").is_none());
    assert!(table.contains_key("hotkeys"));
    assert!(!table.contains_key("terminal"));
    assert!(!table.contains_key("updates"));
    assert!(!text.contains("private"));
}

#[test]
fn merge_keeps_local_only_settings_and_resets_omitted_shared_values() {
    let remote = extract("[appearance]\nopacity = 0.6\n[terminal]\n", &[Part::Appearance, Part::Terminal]);
    let merged = merge(LOCAL, &remote, &[Part::Appearance, Part::Terminal, Part::Shortcuts]).unwrap();
    let table = merged.parse::<toml::Table>().unwrap();
    assert!(merged.starts_with(&format!("version = {CURRENT}\n\n")));
    assert_eq!(table["appearance"]["opacity"].as_float(), Some(0.6));
    assert_eq!(table["appearance"]["background-image"].as_str(), Some(r"C:\local.png"));
    assert_eq!(table["window"]["width"].as_integer(), Some(900));
    assert!(table["window"].get("tab-index").is_none());
    assert_eq!(table["ssh"]["agent-pipe"].as_str(), Some("machine pipe"));
    assert!(!table.contains_key("terminal"));
    assert!(table.contains_key("hotkeys"));
    assert_eq!(table["sync"]["folder"].as_str(), Some("private folder"));
    assert_eq!(table["updates"]["check-automatically"].as_bool(), Some(false));
}

#[test]
fn vault_contains_only_the_encrypted_seal() {
    let sealed = format!("aster-vault:1:{}", "A".repeat(80));
    let source = format!("[vault]\nsealed = '{sealed}'\nmaster-password = 'secret'\nunlocked-key = 'key'\nremember-minutes = 17\n");
    let exported = extract(&source, &[Part::Vault]);
    let table = exported.parse::<toml::Table>().unwrap();
    assert_eq!(table["vault"].as_table().unwrap().len(), 1);
    assert_eq!(table["vault"]["sealed"].as_str(), Some(sealed.as_str()));
    let merged = merge("[vault]\nremember-minutes = 11\n", &exported, &[Part::Vault]).unwrap();
    let table = merged.parse::<toml::Table>().unwrap();
    assert_eq!(table["vault"]["remember-minutes"].as_integer(), Some(11));
    assert_eq!(table["vault"]["sealed"].as_str(), Some(sealed.as_str()));
    assert!(extract("[vault]\nsealed = 'plain password'\n", &[Part::Vault]).is_empty());
}

#[test]
fn merge_refuses_future_schemas() {
    assert!(merge(LOCAL, "[sync]\nmachine = 'desk'\nsaved = 100\nschema = 999\n", &[Part::Appearance]).is_err());
}

#[test]
fn direction_compares_each_side_to_the_last_success() {
    assert_eq!(decide(false, false), Direction::Nothing);
    assert_eq!(decide(true, false), Direction::Upload);
    assert_eq!(decide(false, true), Direction::Download);
    assert_eq!(decide(true, true), Direction::Conflict);
}

#[test]
fn conflict_names_use_the_utc_date() {
    assert_eq!(conflict_name("Desk", 0), "Desk (conflict 1970-01-01)");
    assert_eq!(conflict_name("Desk", 1_709_251_199), "Desk (conflict 2024-02-29)");
}

#[test]
fn rebasing_a_profile_edit_preserves_other_downloaded_profiles() {
    use crate::config::Config;
    let base = Config::parse("[[profiles]]\nid = 'one'\nname = 'First'\n[[profiles]]\nid = 'two'\nname = 'Second'\n").unwrap();
    let mut local = base.clone();
    local.profiles[1].name = "Local edit".into();
    let mut disk = base.clone();
    disk.profiles[0].name = "Remote edit".into();
    disk.profiles.swap(0, 1);
    let merged = rebase_settings(&base, &local, &disk).unwrap();
    let profiles: Vec<_> = merged.profiles.iter().map(|p| (p.id.as_str(), p.name.as_str())).collect();
    assert_eq!(profiles, [("two", "Local edit"), ("one", "Remote edit")]);
}

#[test]
fn profiles_sync_includes_source_visibility() {
    let source = "[builtin-profiles]\nserial-ports = false";
    let shared = extract(source, &[Part::Profiles]);
    assert!(!extract(source, &[Part::Terminal]).contains("builtin-profiles"));
    let merged = merge("", &shared, &[Part::Profiles]).unwrap();
    assert!(!crate::config::Config::parse(&merged).unwrap().builtin_profiles.serial_ports);
}

#[test]
fn sync_names_reject_console_devices_and_keep_similar_names() {
    for name in ["conin$", "ConOut$.json", "CONOUT$ .txt", "LPT¹.log", "cOm0"] {
        assert!(!valid_name(name), "{name}");
    }
    for name in ["console", "COM10", "CONOUT.safe"] {
        assert!(valid_name(name), "{name}");
    }
}

#[test]
fn a_refused_https_address_is_not_called_missing() {
    crate::i18n::set_language("en");
    let mut a = crate::support::ready(crate::config::Config::default());
    a.config.sync.backend = Backend::Https;
    assert_eq!(a.sync_status_text(), "Not set up");
    for url in ["not a url", "http://host/settings"] {
        a.config.sync.url = url.into();
        assert_eq!(a.sync_status_text(), "The address must start with https://");
    }
}

const RICH: &str = "version = 2\ntab-rules-override-profile = false\n[terminal]\nfont-size = 15.0\n[logging]\nmode = 'raw-bytes'\nfolder = 'C:\\logs'\nfile-name = 'a.log'\n[vault]\nremember-minutes = 3\n[extensions]\nindex-url = 'https://a.example/i.json'\ndisabled = ['x']\n[key-tables.move]\ntimeout-ms = 5\n[snippets.s]\ntext = 't'\n[[macros]]\nname = 'm'\nsteps = ['copy']\n[[env-sets]]\nname = 'e'\nvars = { TOKEN = 'plain' }\n[hotkeys]\n'macro.1' = ['F5']\n";

mod before_section_list {
    use super::*;

    #[derive(Deserialize)]
    struct OldHeader {
        #[serde(rename = "machine")]
        _machine: String,
        #[serde(rename = "saved")]
        _saved: u64,
        schema: u32,
        #[serde(default)]
        parts: Option<Vec<Part>>,
    }

    fn keys(part: Part) -> &'static [&'static str] {
        match part {
            Part::Shortcuts => &["hotkeys"],
            Part::Appearance => &["appearance", "colors", "color-schemes", "window", "dock"],
            Part::Profiles => &["profiles", "hidden-profiles", "builtin-profiles", "groups", "profile-defaults"],
            Part::Terminal => &["terminal", "input", "ssh", "panes", "mouse"],
            Part::Vault => &["vault"],
        }
    }

    pub fn merge(local: &str, remote: &str, parts: &[Part]) -> Table {
        let mut local = read_local(local).unwrap();
        let remote: Table = toml::from_str(remote).unwrap();
        let header: OldHeader = remote["sync"].clone().try_into().unwrap();
        check_schema(header.schema).unwrap();
        let remote = config_schema::migrate(Value::Table(remote), header.schema);
        for &part in parts.iter().filter(|part| header.parts.as_ref().is_none_or(|parts| parts.contains(part))) {
            for &key in keys(part) {
                let next = remote.get(key).and_then(|value| filter_shared(key, value).unwrap());
                local.remove(key);
                if let Some(value) = next { local.insert(key.into(), value); }
            }
        }
        local
    }
}

const NEW_SNAPSHOT: &str = r#"tab-rules-override-profile = false

[[macros]]
name = "m"
steps = ["copy"]

[extensions]
index-url = "https://a.example/i.json"

[hotkeys]
"macro.1" = ["F5"]

[key-tables.move]
timeout-ms = 5

[logging]
file-name = "a.log"
mode = "raw-bytes"

[snippets.s]
text = "t"

[sync]
machine = "desk"
parts = ["shortcuts", "appearance", "profiles", "terminal"]
saved = 9
schema = 2

[sync.sections]
hotkeys = ""
key-tables = ""
macros = ""
appearance = ""
colors = ""
color-schemes = ""
window = ""
dock = ""
font = ""
profiles = ""
hidden-profiles = ""
builtin-profiles = ""
groups = ""
profile-defaults = ""
tab-rules = ""
tab-rules-override-profile = ""
terminal = ""
ssh = ""
panes = ""
mouse = ""
accessibility = ""
clipboard = ""
quick-select = ""
snippets = ""
highlights = ""
privacy = ""
logging = ""
notifications = ""
palette = ""
picker = ""
power = ""
extensions = ""

[terminal]
font-size = 15.0
"#;

#[test]
fn a_snapshot_lists_its_sections_and_the_previous_version_reads_it() {
    let snapshot = full_snapshot(RICH, None, &Part::DEFAULT, "", "desk", 9).unwrap();
    assert_eq!(toml::from_str::<Table>(&snapshot).unwrap(), toml::from_str::<Table>(NEW_SNAPSHOT).unwrap());
    let local = "version = 2\n[logging]\nmode = 'plain-text'\n[terminal]\nfont-size = 9.0\n[hotkeys]\ncopy = ['F1']\n[snippets.mine]\ntext = 'x'";
    let merged = before_section_list::merge(local, NEW_SNAPSHOT, &Part::DEFAULT);
    assert_eq!(merged["terminal"]["font-size"].as_float(), Some(15.0));
    assert!(merged["hotkeys"].get("macro.1").is_some() && merged["hotkeys"].get("copy").is_none());
    assert_eq!((merged["logging"]["mode"].as_str(), merged["snippets"]["mine"]["text"].as_str()), (Some("plain-text"), Some("x")));
    assert!(!merged.contains_key("macros"));
    crate::config::Config::parse(&toml::to_string(&merged).unwrap()).unwrap();
}

#[test]
fn a_snapshot_without_the_list_touches_only_the_sections_it_knew() {
    let old = "[terminal]\nfont-size = 11.0\n[sync]\nmachine = 'laptop'\nsaved = 5\nschema = 2\nparts = ['shortcuts', 'appearance', 'profiles', 'terminal']\n";
    let merged: Table = toml::from_str(&merge(RICH, old, &Part::ALL).unwrap()).unwrap();
    let mut expected = read_local(RICH).unwrap();
    expected["terminal"].as_table_mut().unwrap().insert("font-size".into(), Value::Float(11.0));
    expected.remove("hotkeys");
    assert_eq!(merged, expected);
    let plan = Plan::new(RICH, Some(Snapshot { text: old, id: "old" }), &Part::ALL, Some(Base { sections: None, snapshot: "old" }), None, "new").unwrap();
    assert_eq!(toml::from_str::<Table>(&plan.taken).unwrap(), expected);
    assert_eq!((plan.agreed.contains_key("snippets"), plan.agreed.contains_key("vault"), plan.unpublished), (false, false, true));
}

#[test]
fn a_full_snapshot_moves_everything_but_what_belongs_to_the_machine() {
    let snapshot = full_snapshot(RICH, None, &Part::ALL, "", "desk", 9).unwrap();
    let merged: Table = toml::from_str(&merge("[logging]\nfolder = '/var/mine'\n[extensions]\ndisabled = ['y']\n[vault]\nremember-minutes = 8\n[clipboard]\npaste-images = false", &snapshot, &Part::ALL).unwrap()).unwrap();
    assert_eq!((merged["logging"]["folder"].as_str(), merged["logging"]["mode"].as_str()), (Some("/var/mine"), Some("raw-bytes")));
    assert_eq!((merged["extensions"]["disabled"][0].as_str(), merged["extensions"]["index-url"].as_str()), (Some("y"), Some("https://a.example/i.json")));
    assert_eq!(merged["vault"]["remember-minutes"].as_integer(), Some(8));
    assert!(merged.contains_key("macros") && merged.contains_key("key-tables") && !merged.contains_key("clipboard"));
    assert!(!snapshot.contains("env-sets") && !snapshot.contains("logs") && !snapshot.contains("remember-minutes"));
}

#[test]
fn the_first_exchange_of_new_sections_keeps_what_only_one_side_has() {
    let snapshot = |local: &str| full_snapshot(local, None, &Part::DEFAULT, "theirs", "laptop", 5).unwrap();
    let meet = |remote: &str| Plan::new(RICH, Some(Snapshot { text: remote, id: "seen" }), &Part::DEFAULT, Some(Base { sections: None, snapshot: "seen" }), None, "new").unwrap();
    let plan = meet(&snapshot("[terminal]\nfont-size = 11.0\n[quick-select]\npatterns = ['x']\n[logging]\nmode = 'raw-bytes'\nfile-name = 'a.log'"));
    assert_eq!((plan.direction(false, true), plan.direction(false, false), plan.direction(true, true)), (Direction::Download, Direction::Upload, Direction::Conflict));
    assert_eq!(plan.adopted, ["quick-select"]);
    assert!(!plan.agreed.contains_key("snippets") && plan.agreed.contains_key("logging"));
    let merged: Table = toml::from_str(&plan.taken).unwrap();
    assert!(merged.contains_key("snippets") && merged.contains_key("macros") && merged.contains_key("quick-select"));
    assert!(!merged.contains_key("hotkeys"), "sections known before follow the snapshot as they did");
    assert_eq!(meet(&snapshot("[snippets.s]\ntext = 'other'")).direction(false, false), Direction::Conflict);
}

#[test]
fn a_snapshot_keeps_the_labels_and_the_parts_it_had() {
    let local = "[snippets.s]\ntext = 't'\n[mouse]\n[[groups]]\nid = 'mine'\nname = 'mine'\n";
    let sent = |remote: Option<&str>| {
        let remote = remote.map(|text| Snapshot { text, id: "replaced" });
        let snapshot = Plan::new(local, remote, &[Part::Terminal], None, None, "new").unwrap().snapshot("desk", 3).unwrap();
        let (header, values) = read_snapshot(&snapshot).unwrap();
        (header.parts.unwrap(), header.sections.unwrap().into_iter().map(|(name, origin)| format!("{name} {origin}")).collect::<Vec<_>>(), values)
    };
    let (parts, sections, _) = sent(None);
    assert_eq!((parts, sections), (vec![Part::Terminal], vec!["snippets new".to_owned()]));
    let values = "[logging]\nfile-name = 'a.log'\n[[groups]]\nid = 'theirs'\nname = 'theirs'\n[later]\nkey = 1\n";
    let header = "[sync]\nmachine = 'laptop'\nsaved = 5\nschema = 2\nparts = ['profiles', 'terminal']\n";
    let (parts, sections, table) = sent(Some(&format!("{header}sections = {{ ssh = 'a', logging = 'b', groups = 'c', later = 'd' }}\n{values}")));
    assert_eq!((parts, sections), (vec![Part::Profiles, Part::Terminal], ["groups c", "later d", "logging b", "snippets new", "ssh a"].map(str::to_owned).to_vec()));
    assert_eq!((table["groups"][0]["id"].as_str(), table["later"]["key"].as_integer(), table["logging"]["file-name"].as_str()), (Some("theirs"), Some(1), Some("a.log")));
    let (parts, sections, table) = sent(Some(&format!("{header}{values}")));
    assert_eq!((parts, sections.len()), (vec![Part::Profiles, Part::Terminal], 10));
    assert!(sections.contains(&"groups replaced".to_owned()) && sections.contains(&"snippets new".to_owned()) && !table.contains_key("logging") && !table.contains_key("later"));
}

#[test]
fn a_section_sent_anew_by_another_machine_is_met_for_the_first_time() {
    let direction = |base: Base, remote: &str, value: &str| {
        let remote = format!("[sync]\nmachine = 'laptop'\nsaved = 5\nschema = 2\nsections = {{ groups = '{remote}' }}\n{value}");
        Plan::new("[[groups]]\nid = 'mine'\nname = 'mine'\n", Some(Snapshot { text: &remote, id: "now" }), &[Part::Profiles], Some(base), None, "new").unwrap().direction(false, true)
    };
    let theirs = "[[groups]]\nid = 'theirs'\nname = 'theirs'\n";
    let sections = Sections::from([("groups".into(), "a".into())]);
    let current = Base { sections: Some(&sections), snapshot: "before" };
    assert_eq!([direction(current, "a", theirs), direction(current, "a", "")], [Direction::Download; 2]);
    assert_eq!((direction(current, "b", theirs), direction(current, "b", "")), (Direction::Conflict, Direction::Upload));
    let previous = |snapshot| Base { sections: None, snapshot };
    assert_eq!([direction(previous("before"), "before", theirs), direction(previous("now"), "a", "")], [Direction::Download; 2]);
    assert_eq!((direction(previous("before"), "a", theirs), direction(previous(""), "a", "")), (Direction::Conflict, Direction::Upload));
}

#[test]
fn resetting_a_known_section_conflicts_with_a_recreated_snapshot() {
    let parts = &[Part::Appearance];
    let local = "[appearance]\nopacity = 0.6\n";
    let sections = Sections::from([("appearance".into(), "first".into())]);
    let known = remember(local, parts, &sections, None, true).unwrap();
    let remote = full_snapshot(local, None, parts, "second", "Laptop", 3).unwrap();
    let base = Base { sections: Some(&sections), snapshot: "before" };
    let plan = Plan::new("", Some(Snapshot { text: &remote, id: "after" }), parts, Some(base), Some(&known), "here").unwrap();
    assert_eq!(plan.direction(true, true), Direction::Conflict);
    assert!(plan.edited(true));
    assert!(!plan.undisputed.1.contains_key("appearance"));
}

#[test]
fn an_unrecorded_legacy_section_waits_when_a_conflict_copy_is_refused() {
    let parts = &[Part::Appearance];
    let local = "[appearance]\nopacity = 0.6\n";
    let remote = full_snapshot("[appearance]\nopacity = 0.9\n", None, parts, "second", "Laptop", 3).unwrap();
    let base = Base { sections: None, snapshot: "before" };
    let plan = Plan::new(local, Some(Snapshot { text: &remote, id: "after" }), parts, Some(base), None, "here").unwrap();
    assert_eq!(plan.direction(false, true), Direction::Conflict);
    assert_eq!(read_local(&plan.undisputed.0).unwrap(), read_local(local).unwrap());
    assert!(!plan.undisputed.1.contains_key("appearance"));
}

#[test]
fn every_config_section_is_synced_or_known_to_stay_on_the_machine() {
    const LOCAL_SECTIONS: [&str; 7] = ["version", "include", "system", "updates", "sync", "snapshots", "env-sets"];
    let shape = format!("{:#?}", crate::config::Config::default());
    let mut sections: Vec<_> = shape.lines().filter_map(|line| line.strip_prefix("    ")).filter(|line| !line.starts_with(' ')).filter_map(|line| line.split_once(':'))
        .map(|(name, _)| name.replace('_', "-")).filter(|name| !["included", "layers"].contains(&name.as_str())).collect();
    let mut placed: Vec<_> = Part::ALL.iter().flat_map(|part| part.keys()).chain(&LOCAL_SECTIONS).map(|name| (*name).to_owned()).collect();
    sections.sort();
    placed.sort();
    assert_eq!(sections, placed);
}

#[test]
fn a_table_missing_from_the_base_is_merged_entry_by_entry() {
    let parse = |text: &str| crate::config::Config::parse(text).unwrap();
    let base = parse("");
    let edited = parse("[snippets.mine]\ntext = 'a'\n[snippets.both]\ntext = 'edited'\n");
    let disk = parse("[snippets.disk]\ntext = 'b'\n[snippets.both]\ntext = 'disk'\n");
    let merged = rebase_settings(&base, &edited, &disk).unwrap();
    let texts: Vec<_> = merged.snippets.iter().map(|(name, snippet)| (name.as_str(), snippet.text.as_str())).collect();
    assert_eq!(texts, [("both", "edited"), ("disk", "b"), ("mine", "a")]);
}

#[test]
fn a_part_selected_again_is_compared_with_the_values_it_was_left_with() {
    let sealed = |fill: &str| format!("aster-vault:1:{}", fill.repeat(80));
    let vault = |fill: &str| if fill.is_empty() { String::new() } else { format!("[vault]\nsealed = '{}'\n", sealed(fill)) };
    let old = vault("A");
    let snapshot = full_snapshot(&old, None, &[Part::Vault], "label", "laptop", 5).unwrap();
    let sections = Sections::from([("vault".into(), "label".into())]);
    let known = remember(&old, &[Part::Vault], &sections, None, true).unwrap();
    let known = remember("[mouse]\nwheel-lines = 7\n", &[Part::Terminal], &Sections::new(), Some(&known), true).unwrap();
    assert_eq!(["vault", "mouse", "ssh"].map(|key| known[key].0.as_str()), ["label", "", ""]);
    assert!(!known.contains_key("profiles"));
    let direction = |known: Option<&Known>, own: &str, origin: &str, other: &str| {
        let remote = full_snapshot(&vault(other), None, &[Part::Vault], origin, "laptop", 5).unwrap();
        let plan = Plan::new(&vault(own), Some(Snapshot { text: &remote, id: "now" }), &[Part::Vault], None, known, "new").unwrap();
        (plan.direction(false, false), plan.unmet)
    };
    let recalled = |own: &str, other: &str| direction(Some(&known), own, "label", other).0;
    assert_eq!([recalled("B", "A"), recalled("", "A"), recalled("A", "B"), recalled("A", "")], [Direction::Upload, Direction::Upload, Direction::Download, Direction::Download]);
    assert_eq!([recalled("B", "C"), recalled("", "C"), recalled("B", ""), recalled("B", "B")], [Direction::Conflict, Direction::Conflict, Direction::Conflict, Direction::Nothing]);
    for (known, origin) in [(Some(&known), "another"), (None, "label")] {
        assert_eq!(direction(known, "B", origin, "A"), (Direction::Conflict, true));
    }
    assert_eq!(direction(Some(&known), "", "another", "A"), (Direction::Conflict, true));
    assert_eq!(direction(None, "", "label", "A"), (Direction::Nothing, true));
    let plan = Plan::new(&vault("B"), Some(Snapshot { text: &snapshot, id: "now" }), &[Part::Vault], None, Some(&known), "new").unwrap();
    assert!(plan.snapshot("desk", 6).unwrap().contains(&sealed("B")) && plan.taken.contains(&sealed("A")) && plan.kept.contains(&sealed("B")));
}
