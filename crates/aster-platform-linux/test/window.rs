use super::*;

const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false, meta: false };
const ALT: Mods = Mods { ctrl: false, shift: false, alt: true, meta: false };

#[test]
fn ctrl_letters_become_control_characters_and_alt_text_gets_an_escape() {
    assert_eq!(chars_for(Key::Char('C'), CTRL, Some("c")), [Event::Char('\u{3}')]);
    assert_eq!(chars_for(Key::Char('['), CTRL, None), [Event::Char('\u{1b}')]);
    assert!(chars_for(Key::Char('1'), CTRL, Some("1")).is_empty());
    assert_eq!(chars_for(Key::Char('X'), ALT, Some("x")), [Event::AltChar('x')]);
    assert_eq!(chars_for(Key::Char('A'), Mods::NONE, Some("ф")), [Event::Char('ф')]);
    let altgr = Mods { ctrl: true, alt: true, ..Mods::NONE };
    assert_eq!(chars_for(Key::Char('Q'), altgr, Some("@")), [Event::Char('@')]);
}

#[test]
fn keys_map_by_us_position_so_hotkeys_work_on_any_layout() {
    let k = map_key(PhysicalKey::Code(KeyCode::KeyT), &WinitKey::Character("е".into()));
    assert_eq!(k, Key::Char('T'));
    assert_eq!(map_key(PhysicalKey::Code(KeyCode::Equal), &WinitKey::Character("=".into())), Key::Char('='));
    assert_eq!(map_key(PhysicalKey::Code(KeyCode::F11), &WinitKey::Named(NamedKey::F11)), Key::F(11));
    assert_eq!(map_key(PhysicalKey::Code(KeyCode::ShiftLeft), &WinitKey::Named(NamedKey::Shift)), Key::Shift);
    assert_eq!(map_key(PhysicalKey::Code(KeyCode::ControlRight), &WinitKey::Named(NamedKey::Control)), Key::Control);
}

#[test]
fn resize_edges_and_corners() {
    let size = (800.0, 600.0);
    assert_eq!(resize_edge(2.0, 300.0, size, 5.0), Some(ResizeDirection::West));
    assert_eq!(resize_edge(2.0, 2.0, size, 5.0), Some(ResizeDirection::NorthWest));
    assert_eq!(resize_edge(798.0, 598.0, size, 5.0), Some(ResizeDirection::SouthEast));
    assert_eq!(resize_edge(400.0, 300.0, size, 5.0), None);
}

#[test]
fn dropped_file_uris_become_local_paths() {
    assert_eq!(file_uri_path("file:///home/me/a%20b.txt").as_deref(), Some("/home/me/a b.txt"));
    assert_eq!(file_uri_path("file://localhost/tmp/x").as_deref(), Some("/tmp/x"));
    assert_eq!(file_uri_path("file://remote/tmp/x"), None);
    assert_eq!(file_uri_path("https://example.test/x"), None);
    assert_eq!(file_uri_path("file:///bad%zz"), None);
}

#[test]
fn locks_follow_resolved_xkb_symbols_and_ignore_repeats() {
    let code = PhysicalKey::Code;
    let named = WinitKey::Named;
    let symbol = |s: &str| WinitKey::Character(s.into());
    let mut locks = update_locks(0, code(KeyCode::KeyX), &symbol("x"), &symbol("X"), false, false);
    assert_eq!(locks, 64);
    locks = update_locks(locks, code(KeyCode::Numpad2), &named(NamedKey::ArrowDown), &symbol("2"), false, false);
    assert_eq!(locks, 192);
    locks = update_locks(locks, code(KeyCode::CapsLock), &named(NamedKey::CapsLock), &named(NamedKey::CapsLock), false, false);
    assert_eq!(locks, 192);
    locks = update_locks(locks, code(KeyCode::CapsLock), &named(NamedKey::CapsLock), &named(NamedKey::CapsLock), false, true);
    assert_eq!(locks, 128);
}


#[test]
fn keypad_center_switches_between_begin_and_five() {
    assert_eq!(keypad_center(&WinitKey::Named(NamedKey::Clear)), 57427);
    assert_eq!(keypad_center(&WinitKey::Character("5".into())), 57404);
}

#[test]
fn clipboard_offer_serves_plaintext_and_html_from_the_same_selection() {
    use winit::data_transfer::SendData;
    let plain = "красный <";
    let html = "<pre><span style=\"color:#ff0000\">красный &lt;</span></pre>";
    let offer = clipboard_offer(plain.into(), Some(html.into()));
    for (hint, value) in [(TypeHint::Html, html), (TypeHint::Plaintext, plain)] {
        assert!(offer.has_type(&hint));
        assert!(matches!(offer.data_for_type(&hint), Some(SendData::String(data)) if data == value));
    }
    let plain_offer = clipboard_offer(plain.into(), None);
    assert!(!plain_offer.has_type(&TypeHint::Html));
    assert!(plain_offer.has_type(&TypeHint::Plaintext));
}

#[test]
fn portal_activation_follows_the_first_remaining_window() {
    let (tx, rx) = mpsc::channel();
    let mut windows = vec![3, 5, 6];
    let mut targets = Vec::new();
    for _ in 0..4 {
        tx.send(()).unwrap();
        dispatch_hotkeys(&rx, &windows, |id| targets.push(*id));
        if !windows.is_empty() { windows.remove(0); }
    }
    assert_eq!(targets, [3, 5, 6]);
}
