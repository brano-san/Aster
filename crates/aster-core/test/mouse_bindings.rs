use super::*;
use crate::config::Config;
use crate::input::Mods;

#[test]
fn counted_clicks_drags_and_capture_policy_round_trip() {
    let c = Config::parse("[hotkeys]\nnew-tab = [{ binding = 'Ctrl+DoubleClick+Left', mouse-reporting = 'override' }, 'TripleClick+MouseRight']\n").unwrap();
    let chord = Chord::parse("Ctrl-DoubleClick+Left").unwrap();
    assert_eq!(chord.key, Key::Gesture(Gesture::DoubleClick, MouseButton::Left));
    assert!(chord.mods.ctrl);
    assert_eq!(Chord::parse(&chord.to_string()), Some(chord));
    assert!(c.hotkeys.overrides(&Action::NewTab, &[chord]));
    let triple = Chord::parse("TripleClick+Right").unwrap();
    assert!(!c.hotkeys.overrides(&Action::NewTab, &[triple]));
    assert_eq!(Chord::parse("Drag+Middle"), Some(Chord { key: Key::Gesture(Gesture::Drag, MouseButton::Middle), mods: Mods::NONE }));
    assert_eq!(toml::Value::try_from(&c.hotkeys).unwrap().try_into::<Hotkeys>().unwrap(), c.hotkeys);
}

#[test]
fn keyboard_mouse_policy_is_diagnosed_without_losing_the_binding() {
    let c = Config::parse("[hotkeys]\nnew-tab = [{ binding = 'Ctrl+T', mouse-reporting = 'override' }]\n").unwrap();
    assert_eq!(c.hotkeys["new-tab"], ["Ctrl+T"]);
    assert!(!c.hotkeys.overrides(&Action::NewTab, &[Chord::parse("Ctrl+T").unwrap()]));
    assert_eq!(c.hotkeys.reporting_warnings().count(), 1);
}
