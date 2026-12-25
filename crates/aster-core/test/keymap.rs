use super::*;
use crate::input::WheelDirection;
use crate::input::MouseButton;

fn chord(s: &str) -> Chord {
    Chord::parse(s).unwrap_or_else(|| panic!("{s}"))
}

#[test]
fn each_settings_page_and_numbered_pane_resolves_in_the_palette() {
    for index in 0..crate::settings::PAGES.len() {
        let action = Action::SettingsTab(index);
        assert!(Action::all().any(|a| a == action));
        assert_eq!(Action::from_id(&action.id()), Some(action));
    }
    for n in 1..=9 {
        assert_eq!(Action::from_id(&format!("pane-nav-{n}")), Some(Action::PaneNav(n)));
    }
    assert_eq!(Action::from_id("pane-nav-10"), None);
}

#[test]
fn word_actions_use_platform_sequences_and_only_linux_default_bindings() {
    use crate::keys::word_motion;
    assert_eq!(word_motion(false, true), b"\x1b[1;5D");
    assert_eq!(word_motion(true, true), b"\x1b[1;5C");
    assert_eq!(word_motion(false, false), b"\x1bb");
    assert_eq!(word_motion(true, false), b"\x1bf");
    assert!(defaults_for(false).contains(&(Action::NextWord, &["Ctrl-Right"][..])));
    assert!(!defaults_for(true).iter().any(|(a, _)| a == &Action::NextWord || a == &Action::PreviousWord));
}

#[test]
fn parses_binding_strings() {
    assert_eq!(chord("Ctrl-Shift-T"), Chord { key: Key::Char('T'), mods: Mods { ctrl: true, shift: true, ..Mods::NONE } });
    assert_eq!(chord("Ctrl--").key, Key::Char('-'));
    assert!(chord("Ctrl--").mods.ctrl);
    assert_eq!(chord("Ctrl-Shift--"), Chord { key: Key::Char('-'), mods: Mods { ctrl: true, shift: true, ..Mods::NONE } });
    assert_eq!(chord("F11"), Chord { key: Key::F(11), mods: Mods::NONE });
    assert_eq!(chord("Alt-Enter").key, Key::Enter);
    assert_eq!(chord("Ctrl-Alt-[").key, Key::Char('['));
    assert_eq!(chord("Shift-Insert").key, Key::Insert);
    assert_eq!(chord("⌘-Shift-D").mods, Mods { meta: true, shift: true, ..Mods::NONE });
    assert_eq!(Chord::parse("Fn-X"), None);
    assert_eq!(Chord::parse("Ctrl-Nope"), None);
}

#[test]
fn chords_format_back_in_canonical_order() {
    for s in ["Ctrl-Shift-T", "Ctrl-Alt-Left", "F11", "Ctrl--", "Ctrl-Meta-Alt-Shift-Space", "Apps", "Ctrl-NumPlus", "NumMinus", "NumStar", "NumSlash"] {
        assert_eq!(chord(s).to_string(), s);
    }
    assert_eq!(format_binding(&parse_binding("Ctrl-A  Ctrl-B").unwrap()), "Ctrl-A Ctrl-B");
}

#[test]
fn every_default_binding_parses_and_ids_round_trip() {
    for (action, keys) in [true, false].into_iter().flat_map(defaults_for) {
        for k in keys {
            assert!(parse_binding(k).is_some(), "{k}");
        }
        assert_eq!(Action::from_id(&action.id()), Some(action));
    }
    for a in Action::all() {
        assert!(!a.label().is_empty(), "{a:?}");
    }
}

#[test]
fn max_macro_index_has_a_nonzero_hint() {
    let mut keys = Keymap::new(&BTreeMap::from([(format!("macro.{}", usize::MAX), vec!["Ctrl-F12 A".into()])]));
    assert_eq!(keys.press(chord("Ctrl-F12")), Outcome::Pending);
    let [(tail, action)] = keys.hint_entries() else { panic!() };
    assert_eq!(tail, &[chord("A")]);
    let number = (usize::MAX as u128 + 1).to_string();
    assert_eq!(action.source_label(), format!("Run macro {number}"));
    assert!(action.label().contains(&number));
    assert_eq!(Action::RunMacro(0).source_label(), "Run macro 1");
}

#[test]
fn inactive_extension_cannot_claim_tab_binding() {
    let id = "extension.hello:hello.greet";
    let action = Action::from_id(id).unwrap();
    let mut overrides = BTreeMap::from([(id.into(), vec!["Ctrl-Tab".into(), "Ctrl-Shift-Tab".into()])]);
    for mru in [false, true] {
        let mut map = Keymap::with_extensions(&overrides, mru, Vec::new());
        assert_eq!(map.press(chord("Ctrl-Tab")), Outcome::Action(if mru { Action::NextMruTab } else { Action::NextTab }));
        assert_eq!(map.press(chord("Ctrl-Shift-Tab")), Outcome::Action(if mru { Action::PreviousMruTab } else { Action::PreviousTab }));
        let mut active = Keymap::with_extensions(&overrides, mru, vec![(action.clone(), Some("F8"))]);
        assert_eq!(active.press(chord("Ctrl-Tab")), Outcome::Action(action.clone()));
        assert_eq!(active.press(chord("Ctrl-Shift-Tab")), Outcome::Action(action.clone()));
        assert_eq!(active.press(chord("F8")), Outcome::None);
    }
    overrides.insert(id.into(), Vec::new());
    let map = Keymap::with_extensions(&overrides, true, vec![(action.clone(), Some("Ctrl-Tab"))]);
    assert!(map.bindings_of(&action).next().is_none());
}

#[test]
fn keymap_matches_single_and_multi_chord_bindings() {
    let mut overrides = BTreeMap::new();
    overrides.insert("split-top".to_owned(), vec!["Ctrl-K Up".to_owned()]);
    overrides.insert("copy".to_owned(), vec![]);
    let mut k = Keymap::new(&overrides);
    assert_eq!(k.press(chord("Ctrl-Shift-T")), Outcome::Action(Action::NewTab));
    assert_eq!(k.press(chord("Ctrl-Shift-C")), Outcome::None, "copy was unbound by the override");
    assert_eq!(k.press(chord("Ctrl-K")), Outcome::Pending);
    assert_eq!(k.press(chord("Up")), Outcome::Action(Action::SplitTop));
    assert_eq!(k.press(chord("Ctrl-K")), Outcome::Pending);
    assert_eq!(k.press(chord("Ctrl-Shift-T")), Outcome::Action(Action::NewTab), "a broken sequence retries the last chord alone");
    assert_eq!(k.press(chord("Q")), Outcome::None);
}

#[test]
fn platform_defaults_and_overrides_are_applied() {
    let mut overrides = BTreeMap::new();
    overrides.insert("paste".to_owned(), vec!["Ctrl-P".to_owned()]);
    for (windows, pane_up, other_pane_up, shift_insert) in [
        (true, "Ctrl-Alt-Up", "Alt-Shift-K", Outcome::Action(Action::Paste)),
        (false, "Alt-Shift-K", "Ctrl-Alt-Up", Outcome::None),
    ] {
        let mut keymap = Keymap::for_platform(&BTreeMap::new(), false, windows);
        assert_eq!(keymap.press(chord(pane_up)), Outcome::Action(Action::PaneNavUp));
        assert_eq!(keymap.press(chord(other_pane_up)), Outcome::None);
        assert_eq!(keymap.press(chord("Ctrl-Shift-C")), Outcome::Action(Action::Copy));
        assert_eq!(keymap.press(chord("Ctrl-Shift-V")), Outcome::Action(Action::Paste));
        assert_eq!(keymap.press(chord("Shift-Insert")), shift_insert);
        let mut customized = Keymap::for_platform(&overrides, false, windows);
        assert_eq!(customized.press(chord("Ctrl-Shift-V")), Outcome::None);
        assert_eq!(customized.press(chord("Ctrl-P")), Outcome::Action(Action::Paste));
    }
}

#[test]
fn dynamic_action_ids_round_trip_and_bind() {
    for id in ["profile.ssh:prod.example", "profile-selector.own", "profile-selector.built-in", "profile-selector.ssh-config", "profile-selector.serial-ports", "group-selector.team.ops"] {
        let action = Action::from_id(id).unwrap();
        assert_eq!(action.id(), id);
        let overrides = BTreeMap::from([(id.to_owned(), vec!["Ctrl-Shift-E".to_owned()])]);
        assert_eq!(Keymap::new(&overrides).press(chord("Ctrl-Shift-E")), Outcome::Action(action));
    }
    for id in ["profile.", "group-selector. ", "profile-selector.unknown", "unknown.prod"] {
        assert_eq!(Action::from_id(id), None);
    }
}

#[test]
fn mouse_wheel_and_modifier_only_chords_parse_and_match() {
    for (text, canonical, key) in [
        ("MouseMiddle", "MouseMiddle", Key::Mouse(MouseButton::Middle)),
        ("MouseBack", "MouseBack", Key::Mouse(MouseButton::Back)),
        ("MouseForward", "MouseForward", Key::Mouse(MouseButton::Forward)),
        ("Ctrl+WheelUp", "Ctrl-WheelUp", Key::Wheel(WheelDirection::Up)),
        ("Shift+WheelDown", "Shift-WheelDown", Key::Wheel(WheelDirection::Down)),
        ("Ctrl+WheelLeft", "Ctrl-WheelLeft", Key::Wheel(WheelDirection::Left)),
        ("Ctrl-Shift", "Ctrl-Shift", Key::ModifiersOnly),
    ] {
        let input = chord(text);
        assert_eq!(input.key, key);
        assert_eq!(input.to_string(), canonical);
        assert_eq!(chord(canonical), input);
        let bindings = BTreeMap::from([("export-buffer".to_owned(), vec![format!("F8 {text}")])]);
        let mut keymap = Keymap::new(&bindings);
        assert!(!keymap.accepts(input));
        assert_eq!(keymap.press(chord("F8")), Outcome::Pending);
        assert!(keymap.accepts(input));
        assert_eq!(keymap.press(input), Outcome::Action(Action::ExportBuffer));
    }
    assert_eq!(Chord::parse("Ctrl++WheelUp"), None);
}

#[test]
fn continuations_are_empty_without_a_pending_chord() {
    let bindings = BTreeMap::from([("split-right".to_owned(), vec!["Ctrl-K Ctrl-R".to_owned()])]);
    let keymap = Keymap::new(&bindings);
    assert!(keymap.pending().is_empty());
    assert!(keymap.hint_entries().is_empty());
}

#[test]
fn continuations_are_sorted_unique_suffixes_of_the_current_prefix() {
    let bindings = BTreeMap::from([
        ("split-right".to_owned(), vec!["Ctrl-K Ctrl-R".to_owned(), "Ctrl+K Ctrl+R".to_owned()]),
        ("split-bottom".to_owned(), vec!["Ctrl-K Ctrl-B Down".to_owned(), "Ctrl-J Ctrl-B".to_owned()]),
    ]);
    let mut keymap = Keymap::new(&bindings);
    assert_eq!(keymap.press(chord("Ctrl-K")), Outcome::Pending);
    assert_eq!(keymap.pending(), &[chord("Ctrl-K")]);
    assert_eq!(keymap.hint_entries(), &[
        (vec![chord("Ctrl-B"), chord("Down")], Action::SplitBottom),
        (vec![chord("Ctrl-R")], Action::SplitRight),
    ]);

    assert_eq!(keymap.press(chord("Ctrl-B")), Outcome::Pending);
    assert_eq!(keymap.pending(), &[chord("Ctrl-K"), chord("Ctrl-B")]);
    assert_eq!(keymap.hint_entries(), &[(vec![chord("Down")], Action::SplitBottom)]);
}

#[test]
fn continuations_use_overrides_that_replace_default_bindings() {
    let bindings = BTreeMap::from([
        ("split-right".to_owned(), vec!["Ctrl-K Ctrl-R".to_owned()]),
        ("split-bottom".to_owned(), vec!["Ctrl-K Ctrl-Shift-S".to_owned()]),
    ]);
    let mut keymap = Keymap::new(&bindings);
    assert_eq!(keymap.press(chord("Ctrl-Shift-S")), Outcome::None);
    assert_eq!(keymap.press(chord("Ctrl-K")), Outcome::Pending);
    assert_eq!(keymap.hint_entries(), &[
        (vec![chord("Ctrl-R")], Action::SplitRight),
        (vec![chord("Ctrl-Shift-S")], Action::SplitBottom),
    ]);
    assert_eq!(keymap.press(chord("Ctrl-Shift-S")), Outcome::Action(Action::SplitBottom));
    assert!(keymap.hint_entries().is_empty());
}

#[test]
fn named_actions_resolve_through_the_index_like_the_first_table_entry() {
    for (action, id, label) in NAMED {
        let first = NAMED.iter().find(|(a, _, _)| a == action).unwrap();
        assert_eq!(action.id(), first.1);
        assert_eq!(action.label_template(), first.2);
        if action.available() {
            let by_id = NAMED.iter().find(|(a, x, _)| x == id && a.available()).map(|(a, _, _)| a.clone());
            assert_eq!(Action::from_id(id), by_id, "{id}");
        }
        assert!(!label.is_empty());
    }
}

#[test]
fn plain_action_labels_are_their_templates() {
    assert_eq!(Action::SplitRight.source_label(), Action::SplitRight.label_template());
    assert_eq!(Action::Tab(3).source_label(), "Switch to tab 3");
    assert_eq!(format_binding(&vec![chord("Ctrl-K"), chord("Ctrl-R")]), "Ctrl-K Ctrl-R");
}

#[test]
fn binding_indexes_preserve_configured_order_and_conflicts() {
    let map = Keymap::new(&BTreeMap::from([
        ("copy".to_owned(), vec!["Ctrl-B".to_owned(), "Ctrl-K".to_owned()]),
        ("paste".to_owned(), vec!["Ctrl-B".to_owned()]),
    ]));
    for (binding, action) in &map.bindings {
        let expected = map.bindings.iter().filter(|(b, _)| b == binding).map(|(_, a)| a);
        assert!(map.actions_for_binding(binding).eq(expected));
        let expected = map.bindings.iter().filter(|(_, a)| a == action).map(|(b, _)| b);
        assert!(map.bindings_of(action).eq(expected));
    }
}

#[test]
fn first_chord_buckets_preserve_retry_priority_and_clear_hints() {
    let mut keys = Keymap::new(&BTreeMap::from([
        ("split-right".into(), vec!["Ctrl-K A B".into(), "Ctrl-K MouseRight".into(), "C".into()]),
        ("split-bottom".into(), vec!["C D".into(), "MouseRight".into()]),
    ]));
    assert_eq!(keys.press(chord("Ctrl-K")), Outcome::Pending);
    assert_eq!(keys.hint_entries().len(), 2);
    assert_eq!(keys.pointer_binding(chord("MouseRight")).unwrap().1, &Action::SplitRight);
    assert!(keys.accepts(chord("A")));
    assert_eq!(keys.press(chord("A")), Outcome::Pending);
    assert_eq!(keys.hint_entries(), &[(vec![chord("B")], Action::SplitRight)]);
    assert_eq!(keys.press(chord("C")), Outcome::Action(Action::SplitRight));
    assert!(keys.hint_entries().is_empty());
    assert_eq!(keys.pointer_binding(chord("MouseRight")).unwrap().1, &Action::SplitBottom);
    keys.press(chord("Ctrl-K"));
    assert_eq!(keys.hint_entries().len(), 2);
    keys.reset();
    assert!(keys.hint_entries().is_empty());
    assert_eq!(keys.press(chord("A")), Outcome::None);
}

#[test]
fn one_shot_preserves_priority_and_retry_without_an_index() {
    let mut map = Keymap::table(&BTreeMap::from([
        ("split-right".into(), vec!["B".into(), "C".into(), "X Y".into()]),
        ("split-bottom".into(), vec!["B".into(), "X Z".into()]),
    ]));
    assert_eq!(map.table_press(chord("X"), true), Outcome::Pending);
    assert_eq!(map.table_press(chord("C"), true), Outcome::Action(Action::SplitRight));
    assert_eq!(map.table_press(chord("B"), true), Outcome::Action(Action::SplitBottom));
    assert!(map.by_first.get().is_none());
    assert_eq!(map.bindings_of(&Action::SplitRight).next(), Some(&vec![chord("B")]));
}

#[test]
fn capturable_named_keys_round_trip() {
    for &(key, name) in crate::key_names::NAMED {
        assert_eq!(chord(&name.to_lowercase()).key, key);
        let binding = vec![chord("Ctrl-K"), Chord { key, mods: Mods { shift: true, ..Mods::NONE } }];
        assert_eq!(parse_binding(&format_binding(&binding)), Some(binding));
    }
    for n in 1..=24 {
        let c = Chord { key: Key::F(n), mods: Mods::NONE };
        assert_eq!(chord(&c.to_string()), c);
    }
    assert_eq!(chord("Plus").key, Key::Char('='));
    assert_eq!(chord("NumPlus").key, Key::NumPlus);
}

#[test]
fn every_action_without_parameters_has_an_identifier_and_a_label() {
    let source = include_str!("../src/keymap.rs");
    let variants = source.split_once("pub enum Action {").unwrap().1.split_once("\n}").unwrap().0;
    let named = source.split_once("const NAMED: ").unwrap().1.split_once("\n];").unwrap().0;
    let plain: Vec<_> = variants.lines().filter_map(|line| line.trim().strip_suffix(',')).filter(|name| name.chars().all(char::is_alphanumeric)).collect();
    assert!(plain.len() > 200, "{}", plain.len());
    let missing: Vec<_> = plain.into_iter().filter(|name| !named.contains(&format!("(Action::{name}, "))).collect();
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn a_custom_binding_leaves_no_other_action_with_the_same_default() {
    for windows in [true, false] {
        for mru in [true, false] {
            for (_, keys) in defaults_for(windows) {
                for key in keys {
                    let custom = BTreeMap::from([("macro.7".to_owned(), vec![(*key).to_owned()])]);
                    let map = Keymap::for_platform(&custom, mru, windows);
                    let binding = parse_binding(key).unwrap();
                    assert_eq!(map.actions_for_binding(&binding).collect::<Vec<_>>(), [&Action::RunMacro(7)], "{key} windows={windows} mru={mru}");
                }
            }
        }
    }
    let shared = BTreeMap::from([("new-window".to_owned(), vec!["Alt-Shift-K".to_owned()])]);
    let map = Keymap::for_platform(&shared, false, false);
    assert_eq!(map.bindings_of(&Action::PaneNavUp).count(), 0);
}
