use super::*;
use crate::settings;

#[test]
fn layered_snippet_remove_and_rename_round_trip() {
    let other = if SYSTEM == "windows" { "linux" } else { "windows" };
    for prefix in ["".to_owned(), format!("{SYSTEM}.")] {
        for extra in ["", "[snippets.b]\ntext='keep'\n"] {
            let text = format!("{extra}[{prefix}snippets.'a.b']\ntext='abc'\n[{other}.snippets.'a.b']\ntext='other'");
            let mut app = crate::support::ready(Config::parse(&text).unwrap());
            use crate::{keymap::Action, overlay::OverlayKind};
            app.snippet_menu_action("a.b".into(), Action::RenameTab);
            app.choose(OverlayKind::RenameSnippet, "new".into());
            let saved = app.config.to_text();
            let table: Table = toml::from_str(&saved).unwrap();
            let owner = if prefix.is_empty() { &table } else { table[SYSTEM].as_table().unwrap() };
            assert_eq!(owner["snippets"]["new"]["text"].as_str(), Some("abc"));
            app.set_config(Config::parse(&saved).unwrap());
            assert!(!app.config.snippets.contains_key("a.b"));
            app.snippet_menu_action("new".into(), Action::CloseTab);
            app.choose(OverlayKind::DeleteSnippet, "Yes".into());
            let saved = app.config.to_text();
            assert_eq!(Config::parse(&saved).unwrap().snippets.len(), usize::from(!extra.is_empty()));
            let table: Table = toml::from_str(&saved).unwrap();
            assert_eq!(table[other]["snippets"]["a.b"]["text"].as_str(), Some("other"));
        }
    }
}

#[test]
fn inherited_snippet_changes_are_rejected_before_save() {
    let base = "[snippets.a]\ntext='base'";
    let active = format!("[{SYSTEM}.snippets.a]\ntags=['tag']");
    let file = crate::config::IncludedFile::parse("base", base).unwrap();
    for config in [Config::parse(&format!("{base}\n{active}")).unwrap(), Config::parse_with(&active, vec![file.clone()]).unwrap(), Config::parse_with("", vec![file]).unwrap()] {
        let mut app = crate::support::ready(config);
        app.snippet_menu_action("a".into(), crate::keymap::Action::CloseTab);
        app.choose(crate::overlay::OverlayKind::DeleteSnippet, "Yes".into());
        assert_eq!(app.config.snippets["a"].text, "base");
        assert!(!app.take_effects().iter().any(|e| matches!(e, crate::app::Effect::SaveConfig(_))));
    }
}

#[test]
fn platform_tables_merge_nested_keys_replace_arrays_and_leave_the_other_os_alone() {
    let text = "[terminal]\nfont = 'base'\n[quick-select]\npatterns = ['base']\n[windows.terminal]\nfont-size = 19\n[windows.quick-select]\npatterns = ['win']\n[linux.terminal]\nfont = 'linux'";
    let mut windows: Table = toml::from_str(text).unwrap();
    let mut linux = windows.clone();
    apply(&mut windows, "windows").unwrap();
    apply(&mut linux, "linux").unwrap();
    assert_eq!(windows["terminal"]["font"].as_str(), Some("base"));
    assert_eq!(windows["terminal"]["font-size"].as_integer(), Some(19));
    assert_eq!(windows["quick-select"]["patterns"].as_array().unwrap().len(), 1);
    assert_eq!(windows["quick-select"]["patterns"][0].as_str(), Some("win"));
    assert_eq!(linux["terminal"]["font"].as_str(), Some("linux"));
    assert_eq!(linux["quick-select"]["patterns"][0].as_str(), Some("base"));
}

#[test]
fn settings_write_to_the_original_layer_and_preserve_inactive_values() {
    let other = if SYSTEM == "windows" { "linux" } else { "windows" };
    let text = format!("[terminal]\nfont='base'\n[{SYSTEM}.terminal]\nfont='override'\n[{other}.terminal]\nfont='other'");
    let original = Config::parse(&text).unwrap();
    assert_eq!(crate::value_source::setting_source(&original, "terminal.font"), crate::value_source::Source::PlatformLayer);
    let changed = settings::set(&original, "terminal.font", "new".into()).unwrap();
    let changed = settings::set(&changed, "terminal.font-size", 16.into()).unwrap();
    let saved: Table = toml::from_str(&changed.to_text()).unwrap();
    assert_eq!(saved["terminal"]["font"].as_str(), Some("base"));
    assert!(saved["terminal"].get("font-size").is_some());
    assert_eq!(saved[SYSTEM]["terminal"]["font"].as_str(), Some("new"));
    assert_eq!(saved[other]["terminal"]["font"].as_str(), Some("other"));
    assert_eq!(Config::parse(&changed.to_text()).unwrap().terminal.font, "new");
}

fn below(text: &str) -> Vec<(&'static str, Config)> {
    let table: Table = toml::from_str(text).unwrap();
    let platform = toml::to_string(&Table::from_iter([(SYSTEM.to_owned(), Value::Table(table.clone()))])).unwrap();
    let file = |text: &str| vec![crate::config::IncludedFile::parse("base", text).unwrap()];
    vec![
        ("included", Config::parse_with("", file(text)).unwrap()),
        ("included platform", Config::parse_with("", file(&platform)).unwrap()),
        ("included and main", Config::parse_with(text, file(text)).unwrap()),
        ("shared and platform", Config::parse(&toml::to_string(&{ let mut both = table; both.insert(SYSTEM.into(), Value::Table(both.clone())); both }).unwrap()).unwrap()),
    ]
}

fn reload(config: &Config) -> Config {
    Config::parse_with(&config.to_text(), config.included.clone()).unwrap()
}

#[test]
fn deleting_the_last_entry_of_a_list_defined_below_survives_reload() {
    type Case = (&'static str, &'static str, fn(&mut Config), fn(&Config) -> usize);
    let cases: [Case; 9] = [
        ("profiles", "[[profiles]]\nid='p'\nname='P'\ncommand='p.exe'", |c| c.profiles.clear(), |c| c.profiles.len()),
        ("schemes", "[[color-schemes]]\nname='mine'\nforeground='#ffffff'\nbackground='#000000'", |c| c.color_schemes.clear(), |c| c.color_schemes.len()),
        ("macros", "[[macros]]\nname='m'\nsteps=['copy']", |c| c.macros.clear(), |c| c.macros.len()),
        ("groups", "[[groups]]\nid='g'\nname='G'", |c| c.groups.clear(), |c| c.groups.len()),
        ("highlights", "[[highlights]]\npattern='x'\ncolor='#ffffff'", |c| c.highlights.clear(), |c| c.highlights.len()),
        ("tab rules", "[[tab-rules]]\nhost='h'\ncolor='#ffffff'", |c| c.tab_rules.clear(), |c| c.tab_rules.len()),
        ("hidden profiles", "hidden-profiles=['p']", |c| c.hidden_profiles.clear(), |c| c.hidden_profiles.len()),
        ("environment sets", "[[env-sets]]\nname='e'\nvars={A='1'}", |c| c.env_sets.clear(), |c| c.env_sets.len()),
        ("snippet tags", "[snippets.s]\ntext='t'\ntags=['a']", |c| c.snippets.get_mut("s").unwrap().tags.clear(), |c| c.snippets["s"].tags.len()),
    ];
    let mut kept = Vec::new();
    for (name, text, clear, count) in cases {
        for (layer, mut config) in below(text) {
            assert_eq!(count(&config), 1, "{name} from {layer}");
            let included = config.included.clone();
            clear(&mut config);
            let again = reload(&config);
            if count(&again) != 0 { kept.push(format!("{name} from {layer}")); }
            assert_eq!(again.included, included);
        }
    }
    assert!(kept.is_empty(), "{kept:?}");
}

#[test]
fn deleting_one_of_two_entries_defined_below_survives_reload() {
    for (layer, mut config) in below("[[macros]]\nname='a'\nsteps=['copy']\n[[macros]]\nname='b'\nsteps=['copy']") {
        config.macros.remove(0);
        let again = reload(&config);
        assert_eq!(again.macros.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["b"], "{layer}");
    }
}

#[test]
fn unknown_keys_survive_every_edit_from_the_window() {
    let text = "extra = 1\n[terminal]\nscrolback-lines = 5\nfont-size = 12\nscrollback-lines = 25000\n[later.nested]\nkey = 'x'\n[[macros]]\nname = 'a'\nsteps = ['copy']\nspeed = 3\n[[macros]]\nname = 'b'\nsteps = ['copy']\nspeed = 4\n[[highlights]]\npattern = 'x'\ncolor = '#ffffff'\nnote = 'n'\n[[profiles]]\nid = 'p'\nname = 'P'\ncommand = 'p.exe'\nfuture = true";
    for prefix in ["", "[windows.terminal]\nfont='w'\n[linux.terminal]\nfont='l'\n"] {
        let mut config = Config::parse(&format!("{text}\n{prefix}")).unwrap();
        config = settings::set(&config, "terminal.font-size", 20.into()).unwrap();
        config.macros.remove(0);
        let step = config.macros[0].steps[0].clone();
        config.macros[0].steps.push(step);
        config.highlights[0].color = "#000000".into();
        config.profiles[0].name = "Q".into();
        config = reload(&config);
        config = settings::set(&config, "terminal.font-size", Config::default().terminal.font_size.into()).unwrap();
        let saved: Table = toml::from_str(&config.to_text()).unwrap();
        assert_eq!(saved["extra"].as_integer(), Some(1));
        assert_eq!(saved["terminal"]["scrolback-lines"].as_integer(), Some(5));
        assert_eq!(saved["terminal"]["scrollback-lines"].as_integer(), Some(25000));
        assert!(saved["terminal"].get("font-size").is_none(), "a value returned to the default leaves the file");
        assert_eq!(saved["later"]["nested"]["key"].as_str(), Some("x"));
        assert_eq!(saved["macros"].as_array().unwrap().len(), 1);
        assert_eq!((saved["macros"][0]["speed"].as_integer(), saved["macros"][0]["steps"].as_array().unwrap().len()), (Some(4), 2));
        assert_eq!((saved["highlights"][0]["note"].as_str(), saved["highlights"][0]["color"].as_str()), (Some("n"), Some("#000000")));
        assert_eq!((saved["profiles"][0]["future"].as_bool(), saved["profiles"][0]["name"].as_str()), (Some(true), Some("Q")));
        assert_eq!(saved.contains_key("linux"), !prefix.is_empty());
    }
}

#[test]
fn removed_entries_leave_nothing_behind_in_a_kept_source() {
    let mut config = Config::parse("extra = 1\n[hotkeys]\ncopy = ['F5']\n[key-tables.move]\ntimeout-ms = 5\nsplit-right = ['X']\n[snippets.s]\ntext = 't'\n[profile-defaults.local]\nscheme = 'x'").unwrap();
    config.hotkeys.remove("copy");
    config.key_tables.clear();
    config.snippets.clear();
    config.profile_defaults.clear();
    assert_eq!(config.to_text(), "version = 2\n\nextra = 1\n");
}
