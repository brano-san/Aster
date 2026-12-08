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
    assert_eq!(words(r#""D:\Tools and Data\sh.exe" "" "one\"two" D:\data\ 'literal'"#),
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
