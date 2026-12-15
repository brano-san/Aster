use super::*;

#[test]
fn json_comments_and_trailing_commas_respect_literals_and_escaped_quotes() {
    let source = r#"{"url":"https://a/*b*/,}","quote":"x\"//", /* comment */ "a":[1, // next
    ],}"#;
    let v: Value = serde_json::from_str(&json_source(source).unwrap()).unwrap();
    assert_eq!(v["url"], "https://a/*b*/,}");
    assert_eq!(v["quote"], "x\"//");
    assert_eq!(v["a"], serde_json::json!([1]));
    assert!(json_source("/*open").is_err());
}

#[test]
fn command_lines_keep_empty_arguments_literal_quotes_and_trailing_separators() {
    assert_eq!(words(r#""D:\Tools and Data\sh.exe" "" "one\"two" D:\data\ 'literal'"#).unwrap().0,
        [r"D:\Tools and Data\sh.exe", "", "one\"two", r"D:\data\", "'literal'"]);
}

#[test]
fn json_profiles_schemes_fonts_and_shortcuts_map_to_selectable_changes() {
    let p = parse("settings",include_str!("fixtures/import-profiles.jsonc")).unwrap();
    let changes = || p.entries.iter().map(|e| &e.change);
    let profile = changes().find_map(|c| if let Change::Profile(p) = c { Some(p) } else { None }).unwrap();
    assert_eq!(profile.command,r"D:\Tools and Data\shell.exe");
    assert_eq!(profile.args, ["--login"]);
    assert!(profile.hidden);
    assert_eq!(profile.cwd.as_deref(),Some(r"D:\work"));
    assert_eq!(profile.icon.as_deref(),Some("icon.png"));
    let scheme = changes().find_map(|c| if let Change::Scheme(s) = c { Some(s) } else { None }).unwrap();
    assert_eq!(scheme.colors[13],"#AABBCC");
    assert_eq!(scheme.selection.as_deref(),Some("#224466"));
    assert!(changes().any(|c| matches!(c, Change::Size(n) if *n == 15.0)));
    assert!(changes().any(|c| matches!(c, Change::Binding(Action::SplitBottom, key) if key == "Ctrl-Alt-D")));
    assert!(p.skipped.contains(&"profiles.list[0].unmapped".into()));
    assert!(p.skipped.contains(&"keybindings[1]".into()));
}

#[test]
fn toml_import_maps_palette_positions_shell_arguments_window_and_keys() {
    let p = parse("Amber",include_str!("fixtures/import-colors.toml")).unwrap();
    let changes = || p.entries.iter().map(|e| &e.change);
    let scheme = changes().find_map(|c| if let Change::Scheme(s) = c { Some(s) } else { None }).unwrap();
    assert_eq!((&scheme.colors[1], &scheme.colors[13]), (&"#CC1122".to_owned(), &"#FF22AA".to_owned()));
    assert!(changes().any(|c| matches!(c, Change::Profile(p) if p.args == ["-l"] && p.scheme.as_deref() == Some("Amber"))));
    assert!(changes().any(|c| matches!(c, Change::Padding(x,y) if (*x,*y) == (9.0,12.0))));
    assert!(changes().any(|c| matches!(c, Change::Binding(Action::Search, key) if key == "Ctrl-Shift-F")));
    assert!(p.skipped.contains(&"other".into()));
    assert!(p.skipped.contains(&"keyboard.bindings[1]".into()));
}

#[cfg(windows)]
#[test]
fn profiles_expand_environment_in_commands_directories_and_icons() {
    let source = r#"{"profiles":{"defaults":{"icon":"%SystemRoot%\\icon.png"},"list":[{"name":"Local",
        "commandline":"\"%systemroot%\\shell.exe\" \"%USERPROFILE%\" %ASTER_UNRESOLVED_TEST_VAR%",
        "startingDirectory":"%userprofile%\\%ASTER_UNRESOLVED_TEST_VAR%"}]}}"#;
    let preview = parse("settings", source).unwrap();
    let Change::Profile(profile) = &preview.entries[0].change else { panic!() };
    let root = std::env::var("SystemRoot").unwrap();
    let home = std::env::var("USERPROFILE").unwrap();
    assert_eq!(profile.command, format!(r"{root}\shell.exe"));
    assert_eq!(profile.args, [home.clone(), "%ASTER_UNRESOLVED_TEST_VAR%".into()]);
    assert_eq!(profile.cwd, Some(format!(r"{home}\%ASTER_UNRESOLVED_TEST_VAR%")));
    assert_eq!(profile.icon, Some(format!(r"{root}\icon.png")));
    assert_eq!(preview.skipped, ["%ASTER_UNRESOLVED_TEST_VAR%"]);
}

#[test]
fn variable_expansion_is_case_insensitive_bounded_and_single_pass() {
    let env = [("USERPROFILE".to_owned(), "D:\\User One".to_owned()), ("SYSTEMROOT".to_owned(), "%UserProfile%".to_owned())].into();
    let mut remaining = 32;
    let mut skipped = Vec::new();
    assert_eq!(expand_variables("%userprofile%%SystemRoot% %missing% %% 50%", &env, &mut skipped, &mut remaining).unwrap(),
        "D:\\User One%UserProfile% %missing% %% 50%");
    assert_eq!(skipped, ["%missing%"]);
    assert!(expand_variables("%userprofile%", &env, &mut skipped, &mut remaining).is_err());
}

#[test]
fn imported_schemes_and_profile_references_share_the_clean_name() {
    let preview = parse("Sample", r#"{"profiles":{"list":[{"name":"Box","commandline":"sh","colorScheme":"Sample - Sky"}]},"schemes":[{"name":"Sample - Sky"}]}"#).unwrap();
    assert!(preview.entries.iter().any(|e| matches!(&e.change, Change::Scheme(s) if s.name == "Sky")));
    assert!(preview.entries.iter().any(|e| matches!(&e.change, Change::Profile(p) if p.scheme.as_deref() == Some("Sky"))));
}

#[test]
fn import_literal_defaults_budget() {
    let source = serde_json::json!({"profiles": {
        "defaults": {"commandline": "a".repeat(256 * 1024)},
        "list": (0..1000).map(|id| serde_json::json!({"name": id.to_string()})).collect::<Vec<_>>()
    }});
    let mut preview = Preview::default();
    let result = parse_json(&mut preview, &source);
    let bytes = preview.entries.iter().map(|e| match &e.change {
        Change::Profile(p) => p.command.len() * std::mem::size_of::<u8>(),
        _ => 0,
    }).sum::<usize>();
    eprintln!("literal_profiles={} command_bytes={bytes}", preview.entries.len());
    assert!(result.is_err());
    assert!(bytes <= 16 << 20);
}

#[test]
fn import_overrides_replace_large_defaults_before_charging() {
    let source = serde_json::json!({"profiles": {
        "defaults": {"commandline": "a".repeat(256 * 1024), "icon": "shared", "startingDirectory": "home", "colorScheme": "custom"},
        "list": (0..1000).map(|id| serde_json::json!({"name": id.to_string(), "commandline": "local arg"})).collect::<Vec<_>>()
    }});
    let mut preview = Preview::default();
    parse_json(&mut preview, &source).unwrap();
    assert_eq!(preview.entries.len(), 1000);
    let Change::Profile(last) = &preview.entries.last().unwrap().change else { panic!() };
    assert_eq!((&*last.command, &*last.args[0]), ("local", "arg"));
    assert_eq!(last.icon.as_deref(), Some("shared"));
    assert_eq!(last.cwd.as_deref(), Some("home"));
    assert_eq!(last.scheme.as_deref(), Some("custom"));
}

#[test]
fn local_short_arguments_charge_nested_capacities() {
    let line = "x ".repeat(600_000);
    let retained = |args: &Vec<String>| args.capacity() * size_of::<String>() + args.iter().map(String::capacity).sum::<usize>();
    let mut preview = Preview::default();
    let source = serde_json::json!({"profiles":{"list":[{"name":"Local","commandline":line}]}});
    let result = parse_json(&mut preview, &source);
    let bytes: usize = preview.entries.iter().map(|entry| match &entry.change {
        Change::Profile(p) => retained(&p.args) + p.command.capacity(),
        _ => 0,
    }).sum();
    eprintln!("MEASURE short args retained={bytes}");
    assert!(result.is_err() && bytes <= PROFILE_BUDGET);
    let (small, charged) = words("x a b").unwrap();
    assert_eq!(charged, retained(&small));
}
