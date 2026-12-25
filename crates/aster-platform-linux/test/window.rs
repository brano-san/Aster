use super::*;

const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false, meta: false };
const ALT: Mods = Mods { ctrl: false, shift: false, alt: true, meta: false };

#[test]
fn ctrl_letters_become_control_characters_and_alt_text_gets_an_escape() {
    assert!(chars_for(Key::Char('C'), CTRL, Some("c"), Some('c')).eq([Event::Char('\u{3}')]));
    assert!(chars_for(Key::Char('['), CTRL, None, None).eq([Event::Char('\u{1b}')]));
    assert!(chars_for(Key::Char('1'), CTRL, Some("1"), Some('1')).next().is_none());
    assert!(chars_for(Key::Char('X'), ALT, Some("x"), Some('x')).eq([Event::AltChar('x')]));
    assert!(chars_for(Key::Char('A'), Mods::NONE, Some("ф"), Some('ф')).eq([Event::Char('ф')]));
    let altgr = Mods { ctrl: true, alt: true, ..Mods::NONE };
    assert!(chars_for(Key::Char('Q'), altgr, Some("@"), Some('q')).eq([Event::Char('@')]));
    assert!(chars_for(Key::Char('A'), Mods::NONE, Some("e\u{301}🙂"), Some('a')).eq([Event::Char('e'), Event::Char('\u{301}'), Event::Char('🙂')]));
    assert!(chars_for(Key::Char('A'), ALT, Some("ab"), Some('a')).eq([Event::AltChar('a'), Event::AltChar('b')]));
    assert!(chars_for(Key::Char('A'), Mods::NONE, None, None).next().is_none());
    assert!(chars_for(Key::Char('A'), Mods::NONE, Some(""), Some('a')).next().is_none());
}

#[test]
fn ctrl_symbols_and_ctrl_alt_letters_become_control_characters() {
    let shifted = Mods { shift: true, ..CTRL };
    assert!(chars_for(Key::Char('6'), shifted, Some("^"), Some('6')).eq([Event::Char('\u{1e}')]));
    assert!(chars_for(Key::Char('-'), shifted, Some("_"), Some('-')).eq([Event::Char('\u{1f}')]));
    assert!(chars_for(Key::Char('6'), shifted, Some("&"), Some('6')).next().is_none());
    let both = Mods { alt: true, ..CTRL };
    assert!(chars_for(Key::Char('K'), both, Some("k"), Some('k')).eq([Event::AltChar('\u{b}')]));
    assert!(chars_for(Key::Char('R'), both, Some("к"), Some('к')).eq([Event::AltChar('\u{12}')]));
    assert!(chars_for(Key::Char('1'), both, Some("1"), Some('1')).next().is_none());
    let all = Mods { shift: true, ..both };
    assert!(chars_for(Key::Char('K'), all, Some("K"), Some('k')).eq([Event::AltChar('\u{b}')]));
    assert!(chars_for(Key::Char('1'), all, Some("!"), Some('1')).next().is_none());
    assert!(chars_for(Key::Char('E'), both, Some("€"), Some('e')).eq([Event::Char('€')]));
    assert!(chars_for(Key::Char('S'), all, Some("Ś"), Some('s')).eq([Event::Char('Ś')]));
}

#[test]
fn keys_map_by_us_position_so_hotkeys_work_on_any_layout() {
    let k = map_key(PhysicalKey::Code(KeyCode::KeyT), &WinitKey::Character("е".into()));
    assert_eq!(k, Key::Char('T'));
    for (code, symbol, expected) in [
        (KeyCode::KeyC, "с", 'C'), (KeyCode::Slash, ".", '/'), (KeyCode::KeyI, "c", 'C'), (KeyCode::KeyQ, "a", 'A'), (KeyCode::Semicolon, "m", 'M'),
        (KeyCode::Digit1, "&", '1'), (KeyCode::KeyQ, "/", 'Q'), (KeyCode::KeyW, "'", 'W'), (KeyCode::IntlBackslash, "<", '<'),
    ] {
        assert_eq!(map_key(PhysicalKey::Code(code), &WinitKey::Character(symbol.into())), Key::Char(expected));
    }
    assert_eq!(position_char(PhysicalKey::Code(KeyCode::KeyI)), Some('I'));
    assert_eq!(position_char(PhysicalKey::Code(KeyCode::IntlBackslash)), None);
    assert_eq!(map_key(PhysicalKey::Code(KeyCode::Equal), &WinitKey::Character("=".into())), Key::Char('='));
    assert_eq!(map_key(PhysicalKey::Code(KeyCode::F11), &WinitKey::Named(NamedKey::F11)), Key::F(11));
    assert_eq!(map_key(PhysicalKey::Code(KeyCode::ShiftLeft), &WinitKey::Named(NamedKey::Shift)), Key::Shift);
    assert_eq!(map_key(PhysicalKey::Code(KeyCode::ControlRight), &WinitKey::Named(NamedKey::Control)), Key::Control);
}

#[test]
fn a_minimized_window_is_not_shown() {
    for (visible, minimized, expected) in [
        (Some(true), Some(false), true), (Some(true), Some(true), false), (Some(false), Some(false), false),
        (None, None, true), (None, Some(true), false),
    ] {
        assert_eq!(shown(visible, minimized), expected);
    }
}

#[test]
fn a_failed_extra_window_does_not_fail_the_whole_run() {
    let error = || PlatformError::new(-1, "cannot open a window");
    assert!(startup_error(error(), true).is_none());
    assert_eq!(startup_error(error(), false).unwrap().message, error().message);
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
    assert_eq!(keypad_center(&WinitKey::Named(NamedKey::Clear)), FunctionalKey::PadBegin);
    assert_eq!(keypad_center(&WinitKey::Character("5".into())), FunctionalKey::Pad5);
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
    let mut summoned = Vec::new();
    for _ in 0..4 {
        tx.send(()).unwrap();
        tx.send(()).unwrap();
        summoned.push(dispatch_hotkeys(&rx, &windows, |id| targets.push(*id)));
        if !windows.is_empty() { windows.remove(0); }
    }
    assert_eq!(targets, [3, 3, 5, 5, 6, 6]);
    assert_eq!(summoned, [false, false, false, true]);
    assert!(!dispatch_hotkeys(&rx, &windows, |_| unreachable!()));
}

#[test]
fn file_drop_rejects_controls_and_oversized_lists() {
    for suffix in ["%00", "%0A", "%0d", "%1B", "%C2%85"] {
        assert!(file_uri_path(&format!("file:///dir/{suffix}")).is_none());
    }
    assert_eq!(drop_paths(b"# note\r\nfile:///a\r\nfile:///b".as_slice()), ["/a", "/b"]);
    assert!(drop_paths("file:///a\n".repeat(MAX_DROP_FILES + 1).as_bytes()).is_empty());
    assert!(drop_paths(std::io::Read::take(std::io::repeat(b'a'), MAX_DROP_BYTES + 1)).is_empty());
}

#[test]
fn transfer_reuse_close_and_timeout_discard_late_results() {
    let mut transfers = Transfers::default();
    let id = winit::data_transfer::DataTransferId::from_raw(1);
    let deadline = Instant::now();
    let old = AsyncRequestSerial::get();
    let next = AsyncRequestSerial::get();
    for serial in [old, next] {
        transfers.drags.insert(id, FileDrag { reading: None, serial, deadline, window: 4, position: (0., 0.), paths: None, dropped: true });
    }
    assert_eq!(transfers.drag(old), None);
    assert_eq!(transfers.drag(next), Some(id));
    transfers.close(4);
    assert_eq!(transfers.drag(next), None);
    let (tx, rx) = mpsc::channel();
    transfers.clipboard.insert(old, ClipboardRequest { reading: Some(12), window: 1, deadline,
        target: ClipboardTarget::Terminal(true, ClipboardReply(Some(Box::new(move |data| tx.send(data.is_err()).unwrap())))) });
    assert_eq!(transfers.next_deadline(), Some(deadline));
    transfers.expire(deadline);
    assert_eq!(rx.try_recv(), Ok(true));
    assert!(transfers.next_deadline().is_none());
}

#[test]
fn abandoned_clipboard_worker_completes_the_request_once() {
    let (tx, rx) = mpsc::channel();
    let reply = ClipboardReply(Some(Box::new(move |data| tx.send(data.err().map(|e| e.kind())).unwrap())));
    drop(reply);
    assert_eq!(rx.try_recv(), Ok(Some(std::io::ErrorKind::Interrupted)));
    assert!(rx.try_recv().is_err());
}

#[test]
fn replacing_or_closing_a_read_replies_once_and_ignores_late_completion() {
    let mut transfers = Transfers::default();
    let serial = AsyncRequestSerial::get();
    let (tx, rx) = mpsc::channel();
    for ticket in 1..=2 {
        let tx = tx.clone();
        let reply = ClipboardReply(Some(Box::new(move |data| tx.send((ticket, data.is_err())).unwrap())));
        transfers.clipboard.insert(serial, ClipboardRequest {
            window: 4, reading: Some(ticket), deadline: Instant::now() + TRANSFER_TIMEOUT,
            target: ClipboardTarget::Terminal(false, reply),
        });
    }
    assert!(transfers.take_clipboard(1).is_none());
    transfers.close(4);
    assert!(transfers.take_clipboard(2).is_none());
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [(1, true), (2, true)]);
}

include!("../../aster-platform/test/allocations.rs");

#[test]
fn character_iterators_have_no_heap_allocations() {
    let text = "e\u{301}🙂";
    let key = Key::Char('A');
    let mut events = 0;
    let counts = allocations(|| {
        for _ in 0..5000 {
            for mods in [Mods::NONE, ALT] {
                for event in chars_for(key, mods, Some(std::hint::black_box(text)), Some('a')) {
                    std::hint::black_box(event);
                    events += 1;
                }
            }
        }
    });
    eprintln!("chars_for calls=10000 events={events} allocation_counts={counts:?}");
    assert_eq!(events, 10000 * text.chars().count());
    assert_eq!(counts, (0, 0, 0));
}

#[test]
fn copy_failure_notifies_only_origin() {
    let (send, receive) = std::sync::mpsc::channel();
    let callback = |id| {
        let send = send.clone();
        Arc::new(move || send.send(id).unwrap()) as aster_platform::ClipboardFailure
    };
    for html in [None, Some("html".into())] {
        let original = callback(1);
        let pending = Command::Copy("text".into(), html, Some(original.clone()));
        drop(original);
        let Command::Copy(_, _, failure) = pending else { panic!() };
        copy_result(Err::<(), _>("busy"), failure);
        copy_result(Ok::<_, &str>(()), Some(callback(2)));
        assert_eq!(receive.try_recv(), Ok(1));
        assert!(receive.try_recv().is_err());
    }
}
