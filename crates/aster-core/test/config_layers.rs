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
