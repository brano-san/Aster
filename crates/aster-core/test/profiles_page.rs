use super::*;
use crate::profile::{effective, Profile};

fn group(id: &str, name: &str, parent: &str) -> ProfileGroup {
    ProfileGroup { id: id.into(), name: name.into(), parent: (!parent.is_empty()).then(|| parent.into()), ..ProfileGroup::default() }
}

fn profile(id: &str, group: &str, custom: bool) -> ProfileRow {
    ProfileRow { id: id.into(), name: id.into(), source: (!custom).then(|| BuiltinSource::from_builtin_id(id)), group: (!group.is_empty()).then(|| group.into()), ..ProfileRow::default() }
}

fn fixture() -> (Vec<ProfileGroup>, Vec<ProfileRow>) {
    let groups = vec![group("z", "Zulu", ""), group("rack", "Rack", "a"), group("a", "Alpha", "")];
    let profiles = vec![profile("serial:port", "", false), profile("test-host", "Rack", true), profile("shell", "", true), profile("system", "", false), profile("ssh:web", "", false)];
    (groups, profiles)
}

fn header(key: &str) -> TreeKind {
    TreeKind::Header(Header::Group(key.into()))
}

#[test]
fn tree_orders_groups_by_name_and_indents_nested_profiles() {
    let (groups, profiles) = fixture();
    let rows = tree(&groups, &profiles, &BTreeSet::new(), "", false);
    use TreeKind::*;
    assert_eq!(rows.iter().map(|r| r.kind.clone()).collect::<Vec<_>>(), [
        header("a"), header("rack"), Profile(1), header("z"), NewGroup,
        Header(super::Header::Ungrouped), Profile(2), NewProfile,
        Header(super::Header::Source(BuiltinSource::Shells)), Profile(3), Header(super::Header::Source(BuiltinSource::SshConfig)), Profile(4), Header(super::Header::Source(BuiltinSource::SerialPorts)), Profile(0),
        DefaultsHeader, Defaults(ProfileKind::Local), Defaults(ProfileKind::Ssh), Defaults(ProfileKind::Serial), Defaults(ProfileKind::Socket),
    ]);
    assert_eq!((rows[0].indent(1.5), rows[1].indent(1.5), rows[2].indent(1.5)), (0.0, 24.0, 48.0));
}

#[test]
fn search_reveals_matching_profiles_and_ancestors_without_changing_collapse() {
    let (groups, profiles) = fixture();
    let collapsed = BTreeSet::from([Header::Group("a".into()), Header::Source(BuiltinSource::SshConfig)]);
    let visible = tree(&groups, &profiles, &collapsed, "", false);
    assert!(!visible.iter().any(|r| r.kind == header("rack") || r.kind == TreeKind::Profile(4)));
    let matches = tree(&groups, &profiles, &collapsed, "test-host profile", false);
    assert_eq!(matches.into_iter().map(|r| r.kind).collect::<Vec<_>>(), [header("a"), header("rack"), TreeKind::Profile(1)]);
    let ssh = tree(&groups, &profiles, &collapsed, "ssh:web", false);
    assert_eq!(ssh[0].kind, TreeKind::Header(Header::Source(BuiltinSource::SshConfig)));
    assert_eq!(ssh[1].kind, TreeKind::Profile(4));
    assert_eq!(visible, tree(&groups, &profiles, &collapsed, "", false));
}

#[test]
fn invalid_parent_links_keep_groups_and_profiles_reachable_once() {
    let groups = vec![group("a", "Alpha", "b"), group("b", "Beta", "Alpha"), group("c", "Gamma", "missing")];
    let profiles = vec![profile("shell", "Unknown", true), profile("remote", "Beta", true)];
    let rows = tree(&groups, &profiles, &BTreeSet::new(), "", false);
    for key in ["a", "b", "c"] {
        assert_eq!(rows.iter().filter(|r| r.kind == header(key)).count(), 1);
    }
    for i in 0..profiles.len() {
        assert_eq!(rows.iter().filter(|r| r.kind == TreeKind::Profile(i)).count(), 1);
    }
}

#[test]
fn groups_whose_profiles_are_all_hidden_are_hidden_until_hidden_profiles_are_shown() {
    let groups = vec![group("ops", "Ops", ""), group("web", "Web", "ops"), group("empty", "Empty", ""), group("keep", "Keep", ""), group("box", "Box", "keep")];
    let hidden = |id: &str, group: &str| ProfileRow { hidden: true, ..profile(id, group, true) };
    let profiles = vec![
        hidden("one", "Ops"), hidden("two", "Web"), hidden("three", "Keep"),
        ProfileRow { hidden: true, ..profile("ssh:web", "", false) }, profile("shell", "", true),
    ];
    let rows: Vec<_> = tree(&groups, &profiles, &BTreeSet::new(), "", false).into_iter().map(|r| r.kind).collect();
    assert!(!rows.contains(&header("ops")) && !rows.contains(&header("web")));
    assert!(rows.contains(&header("empty")) && rows.contains(&header("keep")) && rows.contains(&header("box")));
    assert!(!rows.contains(&TreeKind::Header(Header::Source(BuiltinSource::SshConfig))));
    assert!(rows.contains(&TreeKind::Header(Header::Ungrouped)));

    let all: Vec<_> = tree(&groups, &profiles, &BTreeSet::new(), "", true).into_iter().map(|r| r.kind).collect();
    for kind in [header("ops"), header("web"), TreeKind::Profile(0), TreeKind::Profile(1), TreeKind::Header(Header::Source(BuiltinSource::SshConfig)), TreeKind::Profile(3)] {
        assert!(all.contains(&kind), "{kind:?}");
    }

    let default = ProfileRow { default: true, ..hidden("main", "Ops") };
    let rows: Vec<_> = tree(&groups, &[default], &BTreeSet::new(), "", false).into_iter().map(|r| r.kind).collect();
    assert!(rows.contains(&header("ops")) && rows.contains(&TreeKind::Profile(0)));
}

#[test]
fn revealing_a_profile_expands_only_its_path() {
    let (groups, profiles) = fixture();
    let other = BTreeSet::from([Header::Group("z".into()), Header::Source(BuiltinSource::SshConfig)]);
    let mut collapsed = other.clone();
    collapsed.extend([Header::Group("a".into()), Header::Group("rack".into())]);
    assert!(!reveal_profile("missing", &groups, &profiles, &mut collapsed));
    assert!(reveal_profile("test-host", &groups, &profiles, &mut collapsed));
    assert_eq!(collapsed, other);
    assert!(!reveal_profile("test-host", &groups, &profiles, &mut collapsed));
    assert!(tree(&groups, &profiles, &collapsed, "", false).iter().any(|r| r.kind == TreeKind::Profile(1)));
    assert!(reveal_profile("ssh:web", &groups, &profiles, &mut collapsed));
    assert_eq!(collapsed, BTreeSet::from([Header::Group("z".into())]));
}

#[test]
fn create_rename_and_delete_group_preserve_profile_membership_and_child_links() {
    let mut config = Config::default();
    let mut new = GroupEditor::new(None, &config.groups);
    new.fields[0] = "Lab".into();
    new.fields[2] = "#aaccee".into();
    new.fields[3] = "L".into();
    new.defaults.insert("local".into(), ProfileDefaults { cwd: Some("/lab".into()), ..ProfileDefaults::default() });
    let lab = new.save(&mut config).unwrap();
    let id = config.groups[lab].id.clone();
    config.groups.push(group("arm", "Devices", "Lab"));
    config.profiles.push(Profile { name: "console".into(), group: Some("Lab".into()), ..Profile::default() });
    config.profiles.push(Profile { name: "test".into(), group: Some("Devices".into()), ..Profile::default() });
    let mut edit = GroupEditor::new(Some(lab), &config.groups);
    edit.fields[0] = "Office".into();
    edit.save(&mut config).unwrap();
    let mut config = Config::parse(&config.to_text()).unwrap();
    assert_eq!(config.groups[lab].id, id);
    assert_eq!(config.groups[1].parent.as_deref(), Some(id.as_str()));
    assert_eq!(config.profiles[0].group.as_deref(), Some("Office"));
    let launched = effective(&config.profiles[1], &config);
    assert_eq!(launched.cwd.as_deref(), Some("/lab"));
    assert_eq!(launched.color.as_deref(), Some("#aaccee"));
    assert_eq!(launched.icon.as_deref(), Some("L"));
    delete_group(&mut config, lab);
    assert_eq!(config.profiles[0].group, None);
    assert_eq!(config.profiles[1].group.as_deref(), Some("Devices"));
    assert_eq!(config.groups.len(), 1);
    assert_eq!(config.groups[0].parent, None);
    assert_eq!(effective(&config.profiles[1], &config).cwd, None);
}

#[test]
fn deleting_a_middle_group_promotes_its_children_one_level() {
    let mut config = Config { groups: vec![group("", "Root", ""), group("branch", "Branch", "Root"), group("leaf", "Leaf", "branch")], ..Config::default() };
    delete_group(&mut config, 1);
    assert_eq!(config.groups[1].parent.as_deref(), Some("Root"));
}

#[test]
fn group_validation_rejects_cycles_duplicates_and_invalid_colors_atomically() {
    let mut config = Config { groups: vec![group("ops", "Ops", ""), group("devices", "Devices", "ops"), group("rack", "Rack", "Devices")], ..Config::default() };
    let before = config.clone();
    let mut edit = GroupEditor::new(Some(0), &config.groups);
    assert_eq!(edit.parent_choices(&config.groups).len(), 1);
    for parent in ["ops", "devices", "rack", "missing"] {
        edit.fields[1] = parent.into();
        assert!(edit.save(&mut config).is_err());
        assert_eq!(config, before);
    }
    edit.fields[1].clear();
    edit.fields[0] = "Devices".into();
    assert!(edit.save(&mut config).is_err());
    edit.fields[0] = "Office".into();
    for color in ["red", "334455", "#ff990x", "#123", "★004"] {
        edit.fields[2] = color.into();
        assert!(edit.save(&mut config).is_err());
        assert_eq!(config, before);
    }
}

#[test]
fn editor_geometry_keeps_the_focused_field_and_actions_visible() {
    use aster_gfx::render::Rect;
    use layout::{editor_layout, EditorHit};
    for (width, height, s) in [(1100.0, 650.0, 1.0), (360.0, 375.0, 1.0), (360.0, 152.0, 1.0), (800.0, 480.0, 1.5)] {
        let area = Rect::new(0.0, 36.0, width, height);
        for focus in [0, 4, 17, 50] {
            let panel = editor_layout(area, s, 3, 51, focus);
            let hit = |r: Rect| panel.hit(r.x + r.w * 0.5, r.y + r.h * 0.5);
            assert_eq!(hit(panel.save), Some(EditorHit::Save));
            assert_eq!(hit(panel.cancel), Some(EditorHit::Cancel));
            for (i, tab) in panel.tabs.iter().enumerate() {
                assert_eq!(hit(*tab), Some(EditorHit::Tab(i)));
            }
            let &(_, slot) = panel.fields.iter().find(|(i, _)| *i == focus).expect("focused field visible");
            assert_eq!(hit(slot), Some(EditorHit::Field(focus)));
            assert!(slot.y >= panel.title.bottom());
            assert!(slot.bottom() <= panel.message.y);
            assert!(panel.frame.x >= area.x && panel.frame.bottom() <= area.bottom());
            assert!(panel.thumb.is_some());
        }
    }
}

#[test]
fn group_defaults_and_profile_actions_use_their_drawn_hit_areas() {
    use aster_gfx::render::Rect;
    use layout::{choice_trigger, editor_layout, field_control, row_action, EditorHit};
    let area = Rect::new(0.0, 36.0, 1000.0, 600.0);
    let panel = editor_layout(area, 1.0, 0, 8, 4);
    let heading = panel.group_defaults.unwrap();
    assert!(panel.tabs.is_empty());
    for &(i, r) in &panel.fields {
        assert_eq!(panel.hit(r.x + 1.0, r.y + 1.0), Some(EditorHit::Field(i)));
        if i >= 4 {
            assert!(r.y >= heading.bottom());
        } else {
            assert!(r.bottom() <= heading.y);
        }
        let control = field_control(r, 1.0);
        let arrow = choice_trigger(control, 1.0);
        assert!(arrow.contains(control.right() - 9.0, control.y + 5.0));
        assert!(!arrow.contains(control.x + 10.0, control.y + 5.0));
    }
    let row = Rect::new(230.0, 80.0, 760.0, 36.0);
    let action = row_action(row, 1.0);
    assert!(row.contains(action.x, action.y));
    assert!(action.right() <= row.right() && action.bottom() <= row.bottom());
}

fn model(p: Profile) -> editor::ProfileEditor {
    editor::ProfileEditor::profile(p, None, &Config::default(), &["Night".into()], &["COM7".into()])
}

fn focus(editor: &mut editor::ProfileEditor, label: &str) {
    let (tab, field) = editor.tabs.iter().enumerate().find_map(|(i, t)| {
        t.fields.iter().position(|f| f.label == label).map(|k| (i, k))
    }).expect("editor field");
    editor.select_tab(tab);
    editor.focus = field;
}

fn set_field(editor: &mut editor::ProfileEditor, label: &str, value: &str) {
    focus(editor, label);
    editor.tabs[editor.tab].fields[editor.focus].value = value.into();
}

#[test]
fn unnamed_profiles_are_named_from_the_effective_connection() {
    for (profile, name) in [
        (Profile { command: "build".into(), args: vec!["all".into()], ..Profile::default() }, "build all"),
        (Profile { ssh: Some("alex@host:2222".into()), ..Profile::default() }, "alex@host:2222"),
        (Profile { socket: Some("tcp://host:8080".into()), ..Profile::default() }, "host:8080"),
        (Profile { serial: Some("COM7:9600,8N1".into()), ..Profile::default() }, "COM7"),
    ] {
        assert_eq!(model(profile).profile_result().unwrap().name, name);
    }
}

#[test]
fn profile_general_options_persist_icon_color_title_and_clear_overrides() {
    let mut editor = model(Profile { command: "build".into(), ..Profile::default() });
    editor.set_icon("★".into());
    set_field(&mut editor, "Color", "#192A3B");
    set_field(&mut editor, "Ignore tab titles from terminal output", "true");
    set_field(&mut editor, "Clear the terminal after connecting", "false");
    let profile = editor.profile_result().unwrap();
    assert_eq!((profile.icon.as_deref(), profile.color.as_deref(), profile.keep_tab_title, profile.clear_after_connect), (Some("★"), Some("#192A3B"), Some(true), Some(false)));
    let config = Config { profiles: vec![profile], ..Config::default() };
    assert_eq!(Config::parse(&config.to_text()).unwrap(), config);
}

#[test]
fn editor_tabs_follow_the_connection_and_keep_keyboard_focus_inside_the_tab() {
    use crate::input::{Key, Mods};
    let local = Profile::new("id", "Shell", "cmd", &[]);
    for (profile, expected) in [
        (local.clone(), vec!["General", "Command", "Advanced", "Colors"]),
        (Profile { ssh: Some("host".into()), ..local.clone() }, vec!["General", "SSH", "Ports", "Advanced", "Algorithms", "Stream", "Colors"]),
        (Profile { serial: Some("COM3".into()), ..local.clone() }, vec!["General", "Serial", "Stream", "Advanced", "Colors"]),
        (Profile { socket: Some("tcp://host:3000".into()), ..local }, vec!["General", "Network", "Stream", "Advanced", "Colors"]),
    ] {
        let mut e = model(profile);
        assert_eq!(e.tabs.iter().map(|tab| tab.label.as_str()).collect::<Vec<_>>(), expected);
        e.key(Key::Tab, Mods { ctrl: true, ..Mods::NONE });
        assert_eq!((e.tab, e.focus), (1, 0));
        e.key(Key::Tab, Mods { shift: true, ..Mods::NONE });
        assert_eq!(e.focus + 1, e.tabs[1].fields.len());
        e.key(Key::Tab, Mods { ctrl: true, shift: true, ..Mods::NONE });
        assert_eq!((e.tab, e.focus), (0, 0));
        e.key(Key::Tab, Mods { ctrl: true, shift: true, ..Mods::NONE });
        assert!(e.colors_tab());
        assert_eq!(e.tabs[e.tab].fields[0].label, "Color scheme");
    }
}

#[test]
fn environment_and_identity_lists_insert_and_delete_individual_rows() {
    use crate::input::{Key, Mods};
    let mut e = model(Profile::new("id", "Shell", "cmd", &[]));
    focus(&mut e, "Environment (key=value)");
    e.insert("A=first=second ");
    e.key(Key::Enter, Mods::NONE);
    e.insert("B=two");
    assert_eq!(e.profile_result().unwrap().env["A"], "first=second ");
    assert_eq!(e.profile_result().unwrap().env["B"], "two");
    e.key(Key::Delete, Mods::NONE);
    assert_eq!(e.profile_result().unwrap().env.len(), 1);
    e.key(Key::Enter, Mods::NONE);
    e.insert("A=duplicate");
    assert!(e.profile_result().is_err());
    let mut e = model(Profile { name: "Host".into(), ssh: Some("host".into()), ..Profile::default() });
    focus(&mut e, "Identity files");
    e.insert("first");
    e.key(Key::Enter, Mods::NONE);
    e.insert("second file");
    assert_eq!(e.profile_result().unwrap().ssh_options.unwrap().identity_files.unwrap(), ["first", "second file"]);
    e.key(Key::Up, Mods::NONE);
    e.key(Key::Delete, Mods::NONE);
    assert_eq!(e.profile_result().unwrap().ssh_options.unwrap().identity_files.unwrap(), ["second file"]);
}

#[test]
fn profile_highlight_editor_adds_and_deletes_pattern_color_pairs() {
    use crate::input::{Key, Mods};
    let mut e = model(Profile::new("id", "Shell", "shell", &[]));
    focus(&mut e, "Highlight pattern");
    e.insert("error");
    e.key(Key::Tab, Mods::NONE);
    e.insert("#cc3300");
    e.key(Key::Enter, Mods::NONE);
    e.insert("notice");
    e.key(Key::Tab, Mods::NONE);
    e.insert("#0088cc");
    assert_eq!(e.profile_result().unwrap().highlights.len(), 2);
    e.key(Key::Delete, Mods::NONE);
    let rules = e.profile_result().unwrap().highlights;
    assert_eq!(rules.len(), 1);
    assert_eq!((&*rules[0].pattern, &*rules[0].color), ("error", "#cc3300"));
}

#[test]
fn login_script_steps_round_trip_with_whitespace_and_delete_as_units() {
    use crate::input::{Key, Mods};
    let mut e = model(Profile { name: "Console".into(), socket: Some("telnet://console".into()), ..Profile::default() });
    focus(&mut e, "Login script · Expect");
    e.insert("login: ");
    e.key(Key::Tab, Mods::NONE);
    e.insert(r"operator\r");
    e.key(Key::Tab, Mods::NONE);
    e.key(Key::Space, Mods::NONE);
    e.key(Key::Tab, Mods::NONE);
    e.key(Key::Space, Mods::NONE);
    e.key(Key::Enter, Mods::NONE);
    e.insert("next");
    let config = Config { profiles: vec![e.profile_result().unwrap()], ..Config::default() };
    let parsed = Config::parse(&config.to_text()).unwrap();
    let launched = effective(&parsed.profiles[0], &parsed);
    let steps = launched.stream.unwrap().options().login;
    assert_eq!(steps.len(), 2);
    assert_eq!((&*steps[0].expect, &*steps[0].send, steps[0].regex, steps[0].optional), ("login: ", r"operator\r", true, true));
    e.key(Key::Tab, Mods::NONE);
    e.key(Key::Delete, Mods::NONE);
    assert_eq!(e.profile_result().unwrap().stream.unwrap().login.unwrap().len(), 1);
}

#[test]
fn serial_fields_compose_a_spec_and_preserve_sparse_defaults() {
    let mut e = model(Profile { name: "Board".into(), serial: Some("COM7".into()), ..Profile::default() });
    assert_eq!(e.profile_result().unwrap().serial.as_deref(), Some("COM7"));
    set_field(&mut e, "Speed", "?");
    set_field(&mut e, "Data bits", "7");
    let partial = e.profile_result().unwrap();
    assert_eq!(partial.serial.as_deref(), Some("COM7:?,7??"));
    let reopened = model(partial);
    assert_eq!(reopened.tabs[1].fields.iter().find(|f| f.label == "Parity").unwrap().value, "");
    set_field(&mut e, "Parity", "even");
    set_field(&mut e, "Stop bits", "2");
    set_field(&mut e, "Flow control", "hardware");
    set_field(&mut e, "Slow send", "true");
    let p = e.profile_result().unwrap();
    assert_eq!(p.serial.as_deref(), Some("COM7:?,7E2,rtscts,slow"));
    let mut def = editor::ProfileEditor::defaults(ProfileKind::Serial, &ProfileDefaults::default(), &Config::default(), &[], &[]);
    set_field(&mut def, "Speed", "9600");
    set_field(&mut def, "Slow send", "true");
    let d = def.defaults_result().unwrap();
    let config = Config { profile_defaults: [("serial".into(), d)].into(), ..Config::default() };
    let config = Config::parse(&config.to_text()).unwrap();
    let bare = Profile { serial: Some("COM7".into()), ..p.clone() };
    assert_eq!(effective(&bare, &config).serial.as_deref(), Some("COM7:9600,8N1,slow"));
    assert_eq!(effective(&p, &config).serial, p.serial);
    set_field(&mut e, "Slow send", "false");
    assert!(!aster_proto::serial::parse(&effective(&e.profile_result().unwrap(), &config).serial.unwrap()).unwrap().slow);
    set_field(&mut e, "Speed", "banana");
    assert!(e.profile_result().is_err());
}

#[test]
fn defaults_editor_merges_group_and_type_values_after_config_round_trip() {
    let mut config = Config { groups: vec![group("ops", "Ops", "")], ..Config::default() };
    let mut e = editor::ProfileEditor::defaults(ProfileKind::Ssh, &ProfileDefaults::default(), &config, &["Night".into()], &[]);
    assert!(e.tabs.iter().flat_map(|tab| &tab.fields).all(|f| !matches!(f.label.as_str(), "Name" | "Hidden" | "Group" | "Command line")));
    set_field(&mut e, "User", "alice");
    set_field(&mut e, "Port", "2222");
    set_field(&mut e, "Input mode", "line-hex");
    set_field(&mut e, "Color scheme", "night");
    config.profile_defaults.insert("ssh".into(), e.defaults_result().unwrap());
    let mut e = editor::ProfileEditor::defaults(ProfileKind::Ssh, &ProfileDefaults::default(), &config, &["Night".into()], &[]);
    set_field(&mut e, "Port", "2200");
    set_field(&mut e, "SSH destination", "example.test");
    set_field(&mut e, "Remember folder", "false");
    config.groups[0].defaults.insert("ssh".into(), e.defaults_result().unwrap());
    let source = Profile { name: "Host".into(), ssh: Some("old.test".into()), command: "ssh".into(), args: vec!["old.test".into()], ..Profile::default() };
    let mut e = editor::ProfileEditor::profile(source, None, &config, &["Night".into()], &[]);
    set_field(&mut e, "Group", "Ops");
    set_field(&mut e, "SSH destination", "");
    config.profiles.push(e.profile_result().unwrap());
    let config = Config::parse(&config.to_text()).unwrap();
    let p = effective(&config.profiles[0], &config);
    assert_eq!(p.ssh.as_deref(), Some("example.test"));
    assert_eq!(p.args, ["example.test"]);
    assert_eq!(p.scheme.as_deref(), Some("Night"));
    let options = p.ssh_options.unwrap();
    assert_eq!((options.user.as_deref(), options.port, options.remember_cwd), (Some("alice"), Some(2200), Some(false)));
    assert_eq!(p.stream.unwrap().input, Some(crate::profile::InputMode::LineHex));
}

#[test]
fn editor_rejects_invalid_address_and_scheme_and_keeps_unsupported_profile_values() {
    let mut e = model(Profile { name: "Lab".into(), socket: Some("tcp://server".into()), ..Profile::default() });
    assert!(e.profile_result().is_err());
    set_field(&mut e, "Telnet or TCP address", "tcp://server:8080");
    set_field(&mut e, "Color scheme", "wrong");
    assert!(e.profile_result().is_err());
    let mut p = Profile { name: "Host".into(), ssh: Some("example.test".into()), ..Profile::default() };
    p.ssh_options = Some(crate::profile::SshOptions {
        algorithms: Some(aster_proto::ssh::AlgorithmOptions { kex: Some(vec!["test".into()]), ..Default::default() }),
        ..Default::default()
    });
    p.cwd = Some("/remote".into());
    p.extra.insert("future-option".into(), toml::Value::Array(vec![toml::Value::Integer(23)]));
    let mut e = model(p.clone());
    set_field(&mut e, "Name", "Renamed");
    let edited = e.profile_result().unwrap();
    let mut expected = p.ssh_options.clone().unwrap();
    expected.user = Some(String::new());
    assert_eq!(edited.ssh_options, Some(expected));
    assert_eq!(edited.cwd, p.cwd);
    let config = Config { profiles: vec![edited], ..Config::default() };
    assert_eq!(Config::parse(&config.to_text()).unwrap().profiles[0].extra, p.extra);
}

#[test]
fn ssh_editor_switches_proxy_fields_and_round_trips_the_connection_method() {
    use aster_proto::ssh::{SshAuth, SshProxy};
    use crate::input::{Key, Mods};
    let mut e = model(Profile { name: "Host".into(), ssh: Some(String::new()), ..Profile::default() });
    set_field(&mut e, "SSH destination", "example.test");
    set_field(&mut e, "Authentication", "interactive");
    focus(&mut e, "Connection method");
    for _ in 0..4 { e.key(Key::Right, Mods::NONE); }
    set_field(&mut e, "SOCKS5 proxy address", "proxy.test");
    assert!(e.profile_result().is_err());
    set_field(&mut e, "SOCKS5 proxy address", "[::1]:1080");
    let p = e.profile_result().unwrap();
    let conf = Config { profiles: vec![p], ..Config::default() };
    let options = Config::parse(&conf.to_text()).unwrap().profiles.remove(0).ssh_options.unwrap();
    assert_eq!(options.proxy, Some(SshProxy::Socks { address: "[::1]:1080".into() }));
    assert_eq!(options.auth, Some(SshAuth::Interactive));
    assert_eq!(options.user.as_deref(), Some(""));
}

#[test]
fn ssh_ports_editor_adds_validates_and_round_trips_a_forward() {
    use aster_proto::ssh_forward::{Forward, ForwardKind};
    use crate::input::{Key, Mods};
    let mut e = model(Profile { name: "Host".into(), ssh: Some("example.test".into()), ..Profile::default() });
    focus(&mut e, "Add port forward");
    e.key(Key::Enter, Mods::NONE);
    assert!(e.profile_result().is_err());
    set_field(&mut e, "Forward type", "remote");
    set_field(&mut e, "Listening address", "[::1]:2222");
    set_field(&mut e, "Forward to", "10.0.0.3:80");
    set_field(&mut e, "Forward description", "Internal site");
    let conf = Config { profiles: vec![e.profile_result().unwrap()], ..Config::default() };
    let mut parsed = Config::parse(&conf.to_text()).unwrap();
    let profile = parsed.profiles.remove(0);
    let options = profile.ssh_options.as_ref().unwrap();
    let rule = &options.forwards.as_ref().unwrap()[0];
    assert_eq!(rule.kind, ForwardKind::Remote);
    assert_eq!(rule.description, "Internal site");
    assert_eq!(rule.resolve().unwrap(), Forward::Remote { bind: "::1".into(), port: 2222, host: "10.0.0.3".into(), host_port: 80 });
    let mut e = model(profile);
    focus(&mut e, "Forward description");
    e.key(Key::Delete, Mods::NONE);
    assert_eq!(e.profile_result().unwrap().ssh_options.unwrap().forwards, Some(Vec::new()));
}

#[test]
fn ssh_algorithm_checkboxes_edit_only_the_selected_category() {
    use aster_proto::ssh::{AlgorithmCatalog, Algorithms};
    use crate::input::{Key, Mods};
    let mut e = model(Profile { name: "Host".into(), ssh: Some("example.test".into()), ..Profile::default() });
    e.set_algorithm_catalog(AlgorithmCatalog {
        supported: Algorithms { cipher: vec!["aes128-ctr".into(), "chacha20-poly1305".into(), "aes256-ctr".into()], ..Algorithms::default() },
        defaults: Algorithms { cipher: vec!["chacha20-poly1305".into(), "aes128-ctr".into()], ..Algorithms::default() },
    });
    focus(&mut e, "aes128-ctr");
    assert_eq!(e.tabs[e.tab].fields[e.focus].checked(), Some(true));
    e.key(Key::Space, Mods::NONE);
    focus(&mut e, "aes256-ctr");
    assert_eq!(e.tabs[e.tab].fields[e.focus].checked(), Some(false));
    e.key(Key::Space, Mods::NONE);
    let profile = e.profile_result().unwrap();
    let configured = profile.ssh_options.unwrap().algorithms.unwrap();
    assert_eq!(configured.cipher.unwrap(), ["chacha20-poly1305", "aes256-ctr"]);
    assert!(configured.kex.is_none() && configured.mac.is_none());
}

#[test]
fn admin_preference_can_inherit_or_explicitly_disable_an_elevated_local_default() {
    let config = Config { profile_defaults: [("local".into(), ProfileDefaults { admin: Some(true), ..ProfileDefaults::default() })].into(), ..Config::default() };
    let mut p = Profile::new("local", "Shell", "shell", &[]);
    assert_eq!(effective(&p, &config).elevated, cfg!(windows));
    p.admin = Some(false);
    let p: Profile = toml::from_str(&toml::to_string(&p).unwrap()).unwrap();
    assert_eq!(p.admin, Some(false));
    assert!(!effective(&p, &config).elevated);
}

#[test]
fn serial_profile_accepts_an_empty_device_and_preserves_line_options() {
    let e = model(Profile { serial: Some(":9600,8N1".into()), ..Profile::default() });
    let profile = e.profile_result().unwrap();
    assert!(!profile.name.is_empty());
    assert_eq!(profile.serial.as_deref(), Some(":9600,8N1"));
    assert!(aster_proto::serial::parse(":9600,8N1").is_err());
}

#[test]
fn files_only_profile_round_trips_through_the_ssh_editor() {
    let mut e = model(Profile { name: "Storage".into(), ssh: Some("example.test".into()), ..Profile::default() });
    set_field(&mut e, "Files only (SFTP)", "true");
    let profile = e.profile_result().unwrap();
    let text = toml::to_string(&profile).unwrap();
    assert!(text.contains("files-only = true"));
    let loaded: Profile = toml::from_str(&text).unwrap();
    assert_eq!(loaded.ssh_options.unwrap().files_only, Some(true));
}

#[test]
fn serial_editor_offers_only_supported_framing_and_flow() {
    let editor = editor::ProfileEditor::defaults(ProfileKind::Serial, &ProfileDefaults::default(), &Config::default(), &[], &[]);
    let offers = |field: &str, value: &str| editor.tabs.iter().flat_map(|tab| &tab.fields).find(|f| f.label == field).unwrap().choices.iter().any(|(key, _)| key == value);
    assert_eq!(offers("Flow control", "xany"), !cfg!(windows));
    assert_eq!(offers("Stop bits", "1.5"), cfg!(windows));
    assert_eq!(offers("Parity", "mark"), cfg!(windows));
    assert_eq!(offers("Parity", "space"), cfg!(windows));
    let local = editor::ProfileEditor::defaults(ProfileKind::Local, &ProfileDefaults::default(), &Config::default(), &[], &[]);
    assert_eq!(local.tabs.iter().flat_map(|tab| &tab.fields).any(|f| f.label == "Run as administrator"), cfg!(windows));
}

#[test]
fn group_visibility_propagates_through_cycles_and_deep_parent_chains() {
    let mut groups = vec![group("a", "A", "b"), group("b", "B", "a")];
    let members = BTreeMap::from([(Header::Group("a".into()), vec![0])]);
    assert_eq!(shown_groups(&groups, &[vec![1], vec![0]], &members, &BTreeMap::new(), false), [true, true]);
    groups = (0..20_000).map(|i| group(&i.to_string(), "name", "")).collect();
    let children: Vec<_> = (0..groups.len()).map(|i| (i + 1 < groups.len()).then_some(i + 1).into_iter().collect()).collect();
    assert!(shown_groups(&groups, &children, &BTreeMap::new(), &BTreeMap::new(), false).into_iter().all(|v| v));
}

#[test]
fn parent_candidates_visit_each_link_once_and_exclude_chains_to_cycles() {
    let groups: Vec<_> = (0..500).map(|i| {
        let name = format!("node{i}");
        let parent = if i == 0 { String::new() } else { format!("node{}", i - 1) };
        group(&name, &name, &parent)
    }).collect();
    let editor = GroupEditor::new(None, &groups);
    crate::group_index::RESOLUTIONS.set(0);
    assert_eq!(editor.parent_choices(&groups).len(), 501);
    assert_eq!(crate::group_index::RESOLUTIONS.get(), 499);
    let mut groups = vec![group("first", "id", ""), group("id", "Second", ""), group("child", "Child", "id"), group("x", "X", "y"), group("y", "Y", "x"), group("z", "Z", "x"), group("lost", "Lost", "gone")];
    let choices = |groups: &[ProfileGroup]| GroupEditor::new(Some(1), groups).parent_choices(groups).into_iter().map(|(key, _)| key).collect::<Vec<_>>();
    assert_eq!(choices(&groups), ["", "first", "lost"]);
    groups[2].parent = Some("first".into());
    assert_eq!(choices(&groups), ["", "child", "first", "lost"]);
    for child in [None, Some(0), Some(1), Some(3)] {
        let valid = crate::group_index::Index::new(&groups).choices(&groups, child);
        for i in 0..groups.len() { assert_eq!(valid.contains(&i), can_parent(&groups, child, i)); }
    }
}

#[test]
fn group_edit_detects_changed_defaults() {
    let mut config = Config { groups: vec![group("ops", "Ops", "")], ..Config::default() };
    let mut edit = GroupEditor::new(Some(0), &config.groups);
    edit.fields[0] = "Renamed".into();
    config.groups[0].defaults.insert("local".into(), ProfileDefaults { cwd: Some("new".into()), ..Default::default() });
    let current = config.groups.clone();
    assert!(edit.save(&mut config).is_err());
    assert_eq!(config.groups, current);
}

#[test]
fn renaming_layout_preserves_unrepresented_fields() {
    let mut profile = Profile {
        id: "pair".into(), name: "Pair".into(),
        layout: Some(crate::session::ProfileLayout::Pane { profile: "shell".into(), cwd: None, options: Default::default() }),
        logging: crate::logging::Overrides { folder: Some("logs".into()), ..Default::default() },
        quick_select_patterns: vec!["word".into()],
        highlights: vec![crate::highlights::HighlightRule { pattern: "test".into(), color: "#cc3300".into(), ..Default::default() }],
        shell_integration: Some(false),
        ..Default::default()
    };
    let mut editor = model(profile.clone());
    set_field(&mut editor, "Name", "Renamed");
    profile.name = "Renamed".into();
    let config = Config { profiles: vec![editor.profile_result().unwrap()], ..Default::default() };
    assert_eq!(Config::parse(&config.to_text()).unwrap().profiles, [profile]);
    let remote = Profile { ssh: Some("host".into()), shell_integration: Some(true), ..Default::default() };
    assert_eq!(model(remote).profile_result().unwrap().shell_integration, Some(true));
}

#[test]
fn presented_profile_fields_can_still_be_cleared() {
    let mut profile = Profile::new("shell", "Shell", "shell", &[]);
    profile.logging.folder = Some("logs".into());
    profile.quick_select_patterns.push("word".into());
    let mut editor = model(profile);
    set_field(&mut editor, "Quick select pattern", "");
    set_field(&mut editor, "Log folder", "");
    let edited = editor.profile_result().unwrap();
    assert!(edited.quick_select_patterns.is_empty());
    assert_eq!(edited.logging.folder, None);
}

#[test]
fn a_group_without_a_declaration_is_listed_like_in_the_profile_picker() {
    let mut profiles: Vec<Profile> = ["one", "two", "three"].map(|id| Profile::new(id, id, "shell", &[])).into();
    for profile in &mut profiles { profile.builtin = false; }
    profiles[0].group = Some(" Lost ".into());
    profiles[1].group = Some("Alpha".into());
    profiles[2].group = Some("  ".into());
    let config = Config { groups: vec![group("a", "Alpha", "")], profiles: profiles.clone(), ..Default::default() };
    let app = crate::app::App::new(config, profiles, true, None, std::sync::Arc::new(|| {}));
    let page = app.fresh_settings_page();
    let rows = tree(&page.groups, &page.profiles, &BTreeSet::new(), "", false);
    let listed = |id: &str| {
        let at = rows.iter().position(|r| matches!(r.kind, TreeKind::Profile(i) if page.profiles[i].id == id)).unwrap();
        rows[..at].iter().rev().find_map(|r| if let TreeKind::Header(h) = &r.kind { Some(h.clone()) } else { None }).unwrap()
    };
    assert_eq!(listed("one"), Header::Group("Lost".into()));
    assert_eq!(listed("two"), Header::Group("a".into()));
    assert_eq!(listed("three"), Header::Ungrouped);
    let picks = app.profile_picks();
    for id in ["one", "two"] {
        let pick = picks.iter().find(|p| p.value.ends_with(id) || p.label == id).unwrap();
        assert_eq!(pick.group, listed(id).label(&page.groups));
    }
}

#[test]
fn type_defaults_that_an_include_would_restore_are_not_reset_silently() {
    use crate::config::{Config, IncludedFile};
    use crate::config_layers::SYSTEM;
    let text = "[profile-defaults.local]\ncwd='C:/base'";
    let file = vec![IncludedFile::parse("base", text).unwrap()];
    let both = format!("{text}\n[{SYSTEM}.profile-defaults.local]\ncwd='C:/top'");
    for (name, text, files, removable) in [("main", text, vec![], true), ("both", both.as_str(), vec![], false), ("included", "", file, false)] {
        let mut a = crate::support::ready(Config::parse_with(text, files.clone()).unwrap());
        a.open_settings();
        let before = a.config.profile_defaults.clone();
        a.take_effects();
        a.reset_defaults(crate::profile::ProfileKind::Local);
        a.reset_defaults(crate::profile::ProfileKind::Local);
        let saved = a.take_effects().into_iter().find_map(|e| if let crate::app::Effect::SaveConfig(text) = e { Some(text) } else { None });
        assert_eq!(saved.is_some(), removable, "{name}");
        assert_eq!(a.config.profile_defaults.is_empty(), removable, "{name}");
        let again = saved.map_or_else(|| a.config.clone(), |text| Config::parse_with(&text, files).unwrap());
        assert_eq!(again.profile_defaults, a.config.profile_defaults, "{name}");
        if !removable { assert_eq!(a.config.profile_defaults, before); }
    }
}
