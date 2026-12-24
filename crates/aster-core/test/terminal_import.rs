use super::*;
use crate::config::Config;

#[test]
fn preview_applies_only_selected_values_and_keeps_profile_scheme_links_after_renaming() {
    let mut config = Config::default();
    config.color_schemes.push(default_scheme("Night"));
    let mut app = App::new(config, Vec::new(), true, None, Arc::new(|| {}));
    app.run(Action::ImportTerminalSettings);
    let kind = app.overlay.as_ref().unwrap().kind;
    let OverlayKind::TerminalImport(id) = kind else { panic!() };
    let mut preview = Preview::default();
    preview.add(Change::Font("First".into()), "");
    preview.add(Change::Font("Second".into()), "Profile");
    preview.add(Change::Scheme(default_scheme("Night")), "");
    preview.add(Change::Profile(Box::new(Profile { name: "Build".into(), command: "sh".into(), scheme: Some("Night".into()), ..Default::default() })), "");
    preview.add(Change::Opacity(0.7), "");
    app.terminal_import_ready(id, Ok(Reply::Preview(preview)));
    app.choose(kind, "1".into());
    app.choose(kind, "4".into());
    let old_opacity = app.config.appearance.opacity;
    app.choose(kind, "apply".into());
    assert_eq!(app.config.terminal.font, "Second");
    assert_eq!(app.config.appearance.opacity, old_opacity);
    assert_eq!(app.config.color_schemes[1].name, "Night 2");
    assert_eq!(app.config.profiles[0].scheme.as_deref(), Some("Night 2"));
    assert_eq!(app.take_effects().iter().filter(|e| matches!(e, Effect::SaveConfig(_))).count(), 1);
}

#[test]
fn closing_the_picker_discards_late_import_results() {
    let mut app = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
    app.run(Action::ImportTerminalSettings);
    let Some(OverlayKind::TerminalImport(id)) = app.overlay.take().map(|o| o.kind) else { panic!() };
    app.terminal_import_ready(id,Ok(Reply::Sources(vec!["settings.json".into()])));
    assert!(app.overlay.is_none());
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::SaveConfig(_))));
}

#[test]
fn shortcuts_used_by_programs_require_explicit_selection() {
    let mut preview = Preview::default();
    for key in ["Ctrl-C", "Ctrl-V", "Ctrl-[", "Enter", "F1", "x", "Ctrl-Shift-C", "Alt-V", "Ctrl-1"] {
        preview.add(Change::Binding(Action::Copy, key.into()), "");
    }
    for (index, entry) in preview.entries.iter().enumerate() {
        assert_eq!(entry.checked, index >= 6);
        assert_eq!(preview.picks()[index + 1].hint.contains(t("Would take the key from programs")), index < 6);
    }
    preview.toggle(0);
    let mut app = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
    app.run(Action::ImportTerminalSettings);
    let kind = app.overlay.as_ref().unwrap().kind;
    let OverlayKind::TerminalImport(id) = kind else { panic!() };
    app.terminal_import_ready(id, Ok(Reply::Preview(preview)));
    app.choose(kind, "apply".into());
    let keys = &app.config.hotkeys[&Action::Copy.id()];
    assert!(keys.iter().any(|key| key == "Ctrl-C"));
    assert!(!keys.iter().any(|key| key == "Ctrl-V"));
}

#[test]
fn independent_imports_keep_duplicate_profiles_and_skip_used_suffixes() {
    let mut preview = Preview::default();
    for name in ["Build", "Build-2", "Build", "Build"] {
        preview.add(Change::Profile(Box::new(Profile::new("", name, "shell", &[]))), "");
    }
    preview.toggle(2);
    preview.toggle(2);
    assert!(preview.entries.iter().all(|e| e.checked));
    let mut app = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
    app.apply_terminal_import(&preview);
    assert_eq!(app.config.profiles.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        ["custom:build", "custom:build-2", "custom:build-3", "custom:build-4"]);
}

#[test]
fn reimport_profiles_reuses_existing_suffixes() {
    let mut app = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
    let mut preview = Preview::default();
    for i in 0..500 {
        let name = if i % 2 == 0 { "Bench" } else { "BENCH!" };
        preview.add(Change::Profile(Box::new(Profile::new("", name, "shell", &[]))), "");
    }
    app.apply_terminal_import(&preview);
    BASE_PROBES.set(0);
    app.apply_terminal_import(&preview);
    let profiles = &app.config.profiles;
    assert_eq!(profiles.len(), 1000);
    assert_eq!(profiles[0].id, "custom:bench");
    for i in 2..=500 { assert_eq!(profiles[i-1].id, format!("custom:bench-{i}")); }
    assert_eq!(profiles[500].id, "custom:bench-501");
    for i in 2..=500 { assert_eq!(profiles[i+499].id, format!("custom:bench-501-{i}")); }
    assert_eq!(BASE_PROBES.get(), 501);
}

#[test]
fn batch_import_matches_sequential_hotkeys() {
    use crate::keymap::{format_binding, parse_binding, Keymap};
    let assignments = [
        (Action::Paste, "Ctrl-Tab"),
        (Action::Copy, "Ctrl-Shift-Tab"),
        (Action::Copy, "Alt-A"),
        (Action::Paste, "Ctrl-K Ctrl-V"),
        (Action::Copy, "Alt+B"),
        (Action::Copy, "Alt-C"),
        (Action::Paste, "Alt+B"),
        (Action::NextTab, "Ctrl+Tab"),
        (Action::PreviousTab, "Ctrl-K Ctrl-V"),
        (Action::Copy, "Alt+A"),
        (Action::Paste, "bad-key-name"),
    ];
    for mru in [true, false] {
        let mut config = Config::default();
        config.appearance.mru_tabs = mru;
        config.hotkeys.insert(Action::Copy.id(), ["Alt-A", "Alt-B", "Ctrl-K Ctrl-V"].map(str::to_owned).into());
        config.hotkeys.insert(Action::Paste.id(), vec!["Alt-A".into()]);
        config.hotkeys.insert(Action::SplitRight.id(), vec!["Alt-A".into()]);
        config.hotkeys.insert("unrecognized-action".into(), vec!["Alt+B".into()]);
        let mut expected = config.hotkeys.clone();
        let mut preview = Preview::default();
        for (action, text) in &assignments {
            preview.entries.push(Entry { change: Change::Binding(action.clone(), (*text).into()), checked: true, source: String::new() });
            let Some(chords) = parse_binding(text) else { continue };
            let keymap = Keymap::with_mru(&expected, mru);
            for other in keymap.actions_for_binding(&chords).filter(|a| *a != action) {
                expected.insert(other.id(), keymap.bindings_of(other).filter(|b| **b != chords).map(format_binding).collect());
            }
            let mut keys: Vec<_> = keymap.bindings_of(action).map(format_binding).collect();
            if !keys.iter().any(|key| key == text) { keys.push((*text).to_owned()); }
            expected.insert(action.id(), keys);
            let mut app = App::new(config.clone(), Vec::new(), true, None, Arc::new(|| {}));
            app.apply_terminal_import(&preview);
            assert_eq!(app.config.hotkeys, expected, "mru={mru}, {text}");
        }
    }
}

#[test]
fn a_key_meant_for_the_file_list_does_not_apply_the_preview_that_replaces_it() {
    let mut a = crate::support::ready(Config::default());
    a.run(Action::ImportTerminalSettings);
    let Some(OverlayKind::TerminalImport(id)) = a.overlay.as_ref().map(|o| o.kind) else { panic!() };
    let mut preview = Preview::default();
    preview.add(Change::Opacity(0.7), "");
    a.terminal_import_ready(id, Ok(Reply::Preview(preview)));
    a.take_effects();
    crate::support::press(&mut a, crate::input::Key::Enter, crate::input::Mods::NONE);
    assert!(a.overlay.is_some());
    crate::support::settle(&mut a);
    crate::support::press(&mut a, crate::input::Key::Enter, crate::input::Mods::NONE);
    assert!(a.overlay.is_none());
}
