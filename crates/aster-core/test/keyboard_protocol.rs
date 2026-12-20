use super::*;

#[test]
fn progressive_keys_preserve_plain_text_and_encode_requested_fields() {
    let ctrl = Mods { ctrl: true, ..Mods::NONE };
    let shift = Mods { shift: true, ..Mods::NONE };
    let event = KeyDetails { unmodified: Some('ф'), shifted: Some('Ф'), base: Some('a'), text: "Ф".into(), ..Default::default() };
    let key = Key::Char('A');
    let seq = |key, mods, mode, d: &KeyDetails, up| encode(key, mods, mode, d, up).map(|p| String::from_utf8(p.bytes).unwrap());
    let dis = TermMode::DISAMBIGUATE_ESC_CODES;
    let all = TermMode::REPORT_ALL_KEYS_AS_ESC;
    let events = TermMode::REPORT_EVENT_TYPES;
    assert_eq!(seq(key, ctrl, TermMode::empty(), &event, false), None);
    assert_eq!(seq(key, shift, dis, &event, false), None);
    assert_eq!(seq(key, ctrl, dis, &event, false).as_deref(), Some("\x1b[1092;5u"));
    assert_eq!(seq(key, shift, all | TermMode::REPORT_ALTERNATE_KEYS | TermMode::REPORT_ASSOCIATED_TEXT, &event, false).as_deref(), Some("\x1b[1092:1060:97;2;1060u"));
    for (key, n) in [(Key::Enter, 13), (Key::Tab, 9), (Key::Backspace, 127)] {
        assert!(seq(key, Mods::NONE, dis | events, &event, false).is_none());
        assert!(seq(key, Mods::NONE, all, &event, true).is_none());
        assert_eq!(seq(key, Mods::NONE, all | events, &event, true), Some(format!("\x1b[{n};1:3u")));
    }
    let repeating = KeyDetails { repeat: true, ..Default::default() };
    assert_eq!(seq(Key::F(3), ctrl, events, &repeating, false).as_deref(), Some("\x1b[13;5:2~"));
    assert_eq!(seq(Key::Left, ctrl, events, &event, true).as_deref(), Some("\x1b[1;5:3D"));
    assert_eq!(seq(Key::Shift, shift, all, &KeyDetails::default(), false).as_deref(), Some("\x1b[57441;2u"));
}

#[test]
fn functional_keys_keep_press_repeat_and_release_bytes() {
    use FunctionalKey::*;
    let mode = TermMode::REPORT_ALL_KEYS_AS_ESC | TermMode::REPORT_EVENT_TYPES;
    for (key, code) in [
        (CapsLock, 57358), (ScrollLock, 57359), (NumLock, 57360), (PrintScreen, 57361), (Pause, 57362),
        (Pad0, 57399), (Pad1, 57400), (Pad2, 57401), (Pad3, 57402), (Pad4, 57403),
        (Pad5, 57404), (Pad6, 57405), (Pad7, 57406), (Pad8, 57407), (Pad9, 57408),
        (PadDecimal, 57409), (PadEnter, 57414), (PadEqual, 57415), (PadSeparator, 57416), (PadLeft, 57417),
        (PadRight, 57418), (PadUp, 57419), (PadDown, 57420), (PadPageUp, 57421), (PadPageDown, 57422),
        (PadHome, 57423), (PadEnd, 57424), (PadInsert, 57425), (PadDelete, 57426), (PadBegin, 57427),
        (MediaPlayPause, 57430), (MediaStop, 57432), (MediaNext, 57435), (MediaPrevious, 57436), (VolumeDown, 57438),
        (VolumeUp, 57439), (VolumeMute, 57440), (RightShift, 57447), (RightControl, 57448), (RightAlt, 57449),
        (RightMeta, 57450),
    ] {
        for (repeat, release, suffix) in [(false, false, ""), (true, false, ";1:2"), (false, true, ";1:3")] {
            let details = KeyDetails { functional: Some(key as u32), repeat, ..Default::default() };
            assert_eq!(encode(Key::Other, Mods::NONE, mode, &details, release).unwrap().bytes, format!("\x1b[{code}{suffix}u").as_bytes());
        }
    }
    for index in 0..10 { assert_eq!(FunctionalKey::pad_digit(index).unwrap() as u32, 57399 + index as u32); }
    assert!(FunctionalKey::pad_digit(10).is_none());
}
