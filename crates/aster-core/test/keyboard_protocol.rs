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
