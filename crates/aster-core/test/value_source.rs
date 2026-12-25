use super::*;
use crate::profile::ProfileGroup;

#[test]
fn settings_report_the_config_file_only_when_they_differ_from_defaults() {
    let config = Config::parse("[terminal]\nfont-size = 18\ncopy-on-select = true").unwrap();
    assert_eq!(setting_source(&config, "terminal.font-size"), Source::ConfigFile);
    assert_eq!(setting_source(&config, "terminal.copy-on-select"), Source::Default);
    assert_eq!(setting_source(&config, "terminal.cursor"), Source::Default);
    assert_eq!(Source::ConfigFile.label().as_deref(), Some("Set in config file"));
    assert_eq!(Source::Default.label(), None);
}

#[test]
fn per_system_defaults_are_named_until_the_user_changes_them() {
    let config = Config::default();
    let expected = if cfg!(windows) { Source::PlatformDefault } else { Source::Default };
    assert_eq!(setting_source(&config, "terminal.font"), expected);
    let changed = Config::parse("[terminal]\nfont = \"Other Mono\"").unwrap();
    assert_eq!(setting_source(&changed, "terminal.font"), Source::ConfigFile);
}

fn grouped(group: Option<&str>) -> Profile {
    Profile { id: "custom:a".into(), name: "A".into(), ssh: Some("me@box".into()), group: group.map(str::to_owned), ..Profile::default() }
}

fn config_with_groups() -> Config {
    let mut config = Config::default();
    let defaults = |keep: Option<bool>| BTreeMap::from([("ssh".to_owned(), ProfileDefaults { keep_tab_title: keep, ..ProfileDefaults::default() })]);
    config.groups = vec![
        ProfileGroup { id: "outer".into(), name: "Outer".into(), defaults: defaults(Some(true)), ..ProfileGroup::default() },
        ProfileGroup { id: "inner".into(), name: "Inner".into(), parent: Some("outer".into()), defaults: defaults(None), ..ProfileGroup::default() },
    ];
    config.profile_defaults.insert("ssh".into(), ProfileDefaults { keep_tab_title: Some(false), clear_after_connect: Some(true), ..ProfileDefaults::default() });
    config
}

use std::collections::BTreeMap;

#[test]
fn profile_values_come_from_the_nearest_group_that_sets_them() {
    let config = config_with_groups();
    let origin = profile_origin(&grouped(Some("Inner")), &config, |d| d.keep_tab_title);
    assert_eq!(origin, Some((true, ProfileOrigin::Group("Outer".into()))));
}

#[test]
fn profile_values_fall_back_to_connection_type_defaults() {
    let config = config_with_groups();
    assert_eq!(profile_origin(&grouped(None), &config, |d| d.keep_tab_title), Some((false, ProfileOrigin::Defaults(crate::profile::ProfileKind::Ssh))));
    assert_eq!(profile_origin(&grouped(Some("Inner")), &config, |d| d.clear_after_connect), Some((true, ProfileOrigin::Defaults(crate::profile::ProfileKind::Ssh))));
    assert_eq!(profile_origin(&grouped(None), &config, |d| d.admin), None);
}

#[test]
fn profile_origins_describe_value_and_source() {
    assert_eq!(ProfileOrigin::Group("Servers".into()).describe("On"), "Inherit · On from group Servers");
    assert_eq!(ProfileOrigin::Defaults(crate::profile::ProfileKind::Ssh).describe("Off"), "Inherit · Off from SSH defaults");
}

#[test]
fn the_profile_editor_shows_where_inherited_values_come_from() {
    let config = config_with_groups();
    let editor = crate::profiles_page::editor::ProfileEditor::profile(grouped(Some("Inner")), None, &config, &[], &[]);
    let shown: Vec<_> = editor.tabs.iter().flat_map(|tab| tab.fields.iter()).map(|field| (field.label.clone(), field.display().to_owned())).collect();
    assert!(shown.contains(&("Ignore tab titles from terminal output".into(), "Inherit · On from group Outer".into())), "{shown:?}");
    assert!(shown.contains(&("Clear the terminal after connecting".into(), "Inherit · On from SSH defaults".into())), "{shown:?}");
}

#[test]
fn values_from_included_files_name_the_file() {
    let files = vec![crate::config::IncludedFile::parse("work.toml", "[terminal]\nscrollback-lines = 5000\nfont-size = 15\n").unwrap()];
    let config = Config::parse_with("include = [\"work.toml\"]\n[terminal]\nfont-size = 16\n", files).unwrap();
    assert_eq!(setting_source(&config, "terminal.scrollback-lines"), Source::Included("work.toml".into()));
    assert_eq!(setting_source(&config, "terminal.font-size"), Source::ConfigFile);
    assert_eq!(Source::Included("work.toml".into()).label().as_deref(), Some("Set in work.toml"));
}

#[test]
fn every_inheritable_choice_of_a_local_profile_names_its_source() {
    let config = Config::parse("[[groups]]\nid = 'work'\nname = 'Work'\n[groups.defaults.local]\non-exit = 'keep'\nkeep-tab-title = true\nclear-after-connect = true\nclipboard-write = 'deny'\nshell-integration = false\nadmin = true\nscheme = 'aster-dark'\nlogging = { mode = 'plain-text' }\n").unwrap();
    let profile = Profile { id: "custom:a".into(), name: "A".into(), command: "a.exe".into(), group: Some("Work".into()), ..Profile::default() };
    let editor = crate::profiles_page::editor::ProfileEditor::profile(profile, None, &config, &[], &[]);
    let fields: Vec<_> = editor.tabs.iter().flat_map(|tab| tab.fields.iter()).filter(|field| field.choices.iter().any(|(key, label)| key.is_empty() && label == "Inherit")).collect();
    assert!(fields.len() >= if cfg!(windows) { 7 } else { 6 }, "{}", fields.len());
    for field in fields {
        assert!(field.inherited.as_deref().is_some_and(|text| text.contains("Work")), "{}: {:?}", field.label, field.inherited);
    }
}
