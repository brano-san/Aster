use super::*;
use crate::app::Effect;
use crate::config::{Bell, Config};
use crate::input::{Event, Mods, MouseButton};
fn app() -> App {
    crate::support::ready(Config::default())
}

fn writes(a: &mut App) -> Vec<Vec<u8>> {
    a.take_effects().into_iter().filter_map(|e| if let Effect::Write { bytes, .. } = e { Some(bytes) } else { None }).collect()
}

fn key(a: &mut App, k: Key) {
    a.on_event(Event::Key { key: k, mods: Mods::NONE, pressed: true });
}

#[test]
fn a_single_line_pastes_at_once() {
    let mut a = app();
    a.paste("echo hi\n".into());
    assert!(a.paste_confirm().is_none());
    assert_eq!(writes(&mut a), [b"echo hi".to_vec()]);
}

#[test]
fn paste_controls_require_confirmation_and_are_filtered_in_both_modes() {
    let controls: String = (0u8..=8).chain(11..=12).chain(14..=31).chain(127..=159).map(char::from).collect();
    for bracketed in [false, true] {
        let mut a = app();
        if bracketed { a.focused_terminal().unwrap().lock().feed(b"\x1b[?2004h"); }
        a.paste(format!("a{controls}\tж🙂\rZ\x1b[20\x1b[201~1~"));
        crate::support::settle(&mut a);
        let dialog = a.paste_confirm().unwrap();
        assert_eq!(dialog.title(), t("The text contains control characters"));
        assert!(writes(&mut a).is_empty());
        key(&mut a, Key::Enter);
        let payload = format!("a{}\tж🙂\rZ [20 [201~1~", " ".repeat(62));
        let expected = if bracketed { format!("\x1b[200~{payload}\x1b[201~") } else { payload };
        assert_eq!(writes(&mut a), [expected.into_bytes()]);
    }
}

#[test]
fn raw_paste_controls_keep_control_keys_and_remove_nested_end_markers() {
    let mut a = app();
    a.set_config(Config::parse("[terminal]\npaste-raw-controls = true").unwrap());
    a.focused_terminal().unwrap().lock().feed(b"\x1b[?2004h");
    a.paste("a\x03\x1b[20\x1b[201~1~z".into());
    crate::support::settle(&mut a);
    key(&mut a, Key::Enter);
    assert_eq!(writes(&mut a), [b"\x1b[200~a\x03z\x1b[201~".to_vec()]);
}

#[test]
fn streamed_paste_filters_controls_before_splitting_into_chunks() {
    let mut a = app();
    let pane = a.focused_pane().unwrap();
    a.focused_terminal().unwrap().lock().feed(b"\x1b[?2004h");
    a.send_paste(pane, "A\x1b[201~\u{009b}🙂", 1, 0);
    let mut sent = Vec::new();
    for effect in a.take_effects() {
        if let Effect::StreamPaste { job, .. } = effect { job.send(&mut sent).unwrap(); }
    }
    assert_eq!(sent, "\x1b[200~A [201~ 🙂\x1b[201~".as_bytes());
}

#[test]
fn dropped_paths_with_control_characters_require_confirmation() {
    let mut a = app();
    a.on_event(Event::DroppedFiles(vec!["/tmp/a\x15b".into()]));
    crate::support::settle(&mut a);
    assert_eq!(a.paste_confirm().unwrap().reason, PasteReason::Controls);
    assert!(writes(&mut a).is_empty());
    key(&mut a, Key::Enter);
    assert_eq!(writes(&mut a), [b"'/tmp/a b'".to_vec()]);
}

#[test]
fn paste_editor_ignores_late_clipboard_and_sends_only_to_the_original_pane() {
    let mut a = app();
    let original = a.focused_pane().unwrap();
    a.run(crate::keymap::Action::PasteSpecial);
    let request = a.paste_request;
    key(&mut a, Key::Escape);
    a.editor_clipboard(request, "stale".into());
    assert!(a.paste_editor.is_none());
    a.run(crate::keymap::Action::PasteSpecial);
    a.editor_clipboard(a.paste_request, "abc".into());
    a.open_default_tab();
    a.on_event(Event::Key { key: Key::Enter, mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true });
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { pane, bytes, .. } if *pane == original && bytes == b"abc")));
}

#[test]
fn paste_replaces_each_line_break_before_warning_trimming_and_bracketing() {
    let mut a = app();
    a.set_config(Config::parse("[terminal]\npaste-newlines-as-spaces = true\ntrim-whitespace-on-paste = false").unwrap());
    a.on_event(Event::Pasted(" a\r\n\n b\rc\n".into()));
    assert!(a.paste_confirm().is_none());
    assert_eq!(writes(&mut a), [b" a   b c ".to_vec()]);
    a.focused_terminal().unwrap().lock().feed(b"\x1b[?2004h");
    a.set_config(Config::parse("[terminal]\npaste-newlines-as-spaces = true").unwrap());
    a.on_event(Event::Pasted(" a\r\n\n b\rc\n".into()));
    assert_eq!(writes(&mut a), [b"\x1b[200~a   b c\x1b[201~".to_vec()]);
}

#[test]
fn several_lines_wait_for_confirmation() {
    let mut a = app();
    a.paste("rm a\r\nrm b\n".into());
    crate::support::settle(&mut a);
    assert_eq!(a.paste_confirm().map(|c| c.lines().count()), Some(2));
    assert!(writes(&mut a).is_empty());
    key(&mut a, Key::Enter);
    assert_eq!(writes(&mut a), [b"rm a\rrm b".to_vec()]);
    assert!(a.paste_confirm().is_none());
}

#[test]
fn the_text_can_be_joined_into_one_line_or_dropped() {
    let mut a = app();
    a.paste("ls\n  -la\n".into());
    crate::support::settle(&mut a);
    key(&mut a, Key::Right);
    key(&mut a, Key::Enter);
    assert_eq!(writes(&mut a), [b"ls -la".to_vec()]);
    a.paste("a\nb".into());
    crate::support::settle(&mut a);
    key(&mut a, Key::Escape);
    assert!(writes(&mut a).is_empty());
    assert!(a.paste_confirm().is_none());
}

#[test]
fn buttons_respond_to_clicks() {
    let mut a = app();
    a.paste("a\nb".into());
    let geo = a.paste_geometry().unwrap();
    let r = geo.buttons[0];
    a.on_event(Event::MouseDown { x: r.x + 3.0, y: r.y + 3.0, button: MouseButton::Left, clicks: 1 });
    assert_eq!(writes(&mut a), [b"a\rb".to_vec()]);
}

#[test]
fn programs_with_bracketed_paste_get_the_text_without_asking() {
    let mut a = app();
    let pane = a.focused_pane().unwrap();
    a.panes[&pane].terminal.lock().feed(b"\x1b[?2004h");
    a.paste("a\nb".into());
    assert!(a.paste_confirm().is_none());
    assert_eq!(writes(&mut a), [b"\x1b[200~a\rb\x1b[201~".to_vec()]);
}

#[test]
fn the_warning_can_be_turned_off() {
    let mut a = app();
    let mut config = Config::default();
    config.terminal.warn_on_multiline_paste = false;
    a.set_config(config);
    a.paste("a\nb".into());
    assert!(a.paste_confirm().is_none());
}

#[test]
fn trailing_newlines_alone_do_not_make_text_multiline() {
    assert_eq!(payload_lines("echo hi\r\n\n  ", true).count(), 1);
    assert_eq!(one_line("a \n\n b\r\n"), "a b");
}

#[test]
fn mixed_line_endings_are_shown_and_joined_in_the_confirmation() {
    let mut a = app();
    a.paste("first\rsecond\r\nthird\nfourth".into());
    crate::support::settle(&mut a);
    assert!(a.paste_confirm().unwrap().lines().eq(["first", "second", "third", "fourth"]));
    key(&mut a, Key::Right);
    key(&mut a, Key::Enter);
    assert_eq!(writes(&mut a), [b"first second third fourth".to_vec()]);
}

#[test]
fn paste_normalizes_crlf_even_when_trimming_is_disabled() {
    let mut a = app();
    a.set_config(Config::parse("[terminal]\ntrim-whitespace-on-paste = false\nwarn-on-multiline-paste = false").unwrap());
    a.paste(" a\r\nb\r\n".into());
    assert_eq!(writes(&mut a), [b" a\rb\r".to_vec()]);
}

#[test]
fn disabling_bracketed_paste_restores_the_multiline_warning() {
    let mut a = app();
    a.set_config(Config::parse("[terminal]\nbracketed-paste = false").unwrap());
    a.focused_terminal().unwrap().lock().feed(b"\x1b[?2004h");
    a.paste("a\rb".into());
    crate::support::settle(&mut a);
    assert!(a.paste_confirm().is_some());
    key(&mut a, Key::Enter);
    assert_eq!(writes(&mut a), [b"a\rb".to_vec()]);
}

#[test]
fn large_paste_uses_a_strict_utf8_byte_limit_in_bracketed_mode() {
    let mut a = app();
    a.focused_terminal().unwrap().lock().feed(b"\x1b[?2004h");
    a.paste("é".repeat(2560));
    crate::support::settle(&mut a);
    assert!(a.paste_confirm().is_none());
    assert_eq!(writes(&mut a)[0].len(), 5120 + 12);
    a.paste("é".repeat(2561));
    crate::support::settle(&mut a);
    assert!(a.paste_confirm().is_some());
    assert!(writes(&mut a).is_empty());
    key(&mut a, Key::Enter);
    assert_eq!(writes(&mut a)[0].len(), 5122 + 12);
}

#[test]
fn large_single_line_offers_edit_and_cancel_for_navigation_and_clicks() {
    let mut a = app();
    let text = "x".repeat(8000);
    a.paste(text.clone());
    crate::support::settle(&mut a);
    let geo = a.paste_geometry().unwrap();
    assert_eq!(geo.buttons.len(), 3);
    key(&mut a, Key::Left);
    assert_eq!(a.paste_confirm().unwrap().button, 2);
    key(&mut a, Key::Tab);
    assert_eq!(a.paste_confirm().unwrap().button, 0);
    key(&mut a, Key::Right);
    key(&mut a, Key::Enter);
    assert!(writes(&mut a).is_empty());
    assert!(a.paste_editor.is_some());
    key(&mut a, Key::Escape);
    a.paste(text.clone());
    crate::support::settle(&mut a);
    let cancel = geo.buttons[2];
    a.paste_click(cancel.x + 1.0, cancel.y + 1.0);
    assert!(a.paste_confirm().is_none());
    assert!(writes(&mut a).is_empty());
    a.paste(text.clone());
    crate::support::settle(&mut a);
    let paste = geo.buttons[0];
    a.paste_click(paste.x + 1.0, paste.y + 1.0);
    assert_eq!(writes(&mut a), [text.into_bytes()]);
}

#[test]
fn disabling_the_size_limit_keeps_the_multiline_warning() {
    let mut a = app();
    a.set_config(Config::parse("[terminal]\nlarge-paste-warning-kib = 0").unwrap());
    a.paste("x".repeat(8000));
    assert!(a.paste_confirm().is_none());
    a.paste("a\nb".into());
    assert!(a.paste_confirm().is_some());
}

#[test]
fn warning_reason_prioritizes_size_and_respects_both_settings() {
    assert_eq!(paste_warning(5120, 1, false, true, 5), None);
    assert_eq!(paste_warning(5121, 1, true, false, 5), Some(PasteReason::Large));
    assert_eq!(paste_warning(5121, 2, false, true, 5), Some(PasteReason::Large));
    assert_eq!(paste_warning(5121, 2, false, true, 0), Some(PasteReason::Multiline));
    assert_eq!(paste_warning(5121, 2, false, false, 0), None);
    assert_eq!(paste_warning(5121, 2, true, true, 0), None);
}

#[test]
fn audible_bell_with_animations_off_requests_attention_if_sound_is_unavailable() {
    let mut a = app();
    a.set_config(Config::parse("[appearance]\nanimations = false\n[terminal]\nbell = 'audible'").unwrap());
    let pane = a.focused_pane().unwrap();
    for focused in [true, false] {
        a.on_event(Event::Focus(focused));
        a.last_bell_reset();
        a.terminal(pane).unwrap().lock().feed(b"\x07");
        a.woken();
        a.flash_bell();
        let effects = a.take_effects();
        assert!(effects.iter().any(|e| matches!(e, Effect::Beep)));
        assert_eq!(effects.iter().filter(|e| matches!(e, Effect::Attention)).count(), 1);
        assert_eq!(a.bell_alpha(pane, a.clock()), 0.0);
    }
}

#[test]
fn background_bell_attention_can_be_disabled_independently_of_sound() {
    let mut a = app();
    a.on_event(Event::Focus(false));
    for enabled in [false, true] {
        a.set_config(Config::parse(&format!("[terminal]\nbell = 'audible'\nbell-attention = {enabled}")).unwrap());
        a.last_bell_reset();
        a.focused_terminal().unwrap().lock().feed(b"\x07");
        a.woken();
        let effects = a.take_effects();
        assert!(effects.iter().any(|e| matches!(e, Effect::Beep)));
        assert_eq!(effects.iter().any(|e| matches!(e, Effect::Attention)), enabled);
    }
}

#[test]
fn the_bell_flashes_the_pane_once_per_burst_or_asks_for_a_sound() {
    let mut a = app();
    let pane = a.focused_pane().unwrap();
    a.panes[&pane].terminal.lock().feed(b"\x07\x07\x07");
    a.woken();
    assert!(a.bell_alpha(pane, a.clock()) > 0.0);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Beep)));
    let mut config = Config::default();
    config.terminal.bell = Bell::Audible;
    a.set_config(config);
    a.last_bell_reset();
    a.panes[&pane].terminal.lock().feed(b"\x07\x07");
    a.woken();
    assert_eq!(a.take_effects().iter().filter(|e| matches!(e, Effect::Beep)).count(), 1);
}

#[test]
fn mixed_broadcast_modes_require_confirmation_before_any_write() {
    let mut a = app();
    a.run(crate::keymap::Action::SplitRight);
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.panes[&pane].terminal.lock().feed(b"\x1b[?2004h");
    a.run(crate::keymap::Action::BroadcastToTab);
    a.paste("one\ntwo".into());
    assert_eq!(a.paste_confirm().unwrap().reason, PasteReason::Multiline);
    assert!(writes(&mut a).is_empty());
    a.paste_confirm = None;
    for p in a.panes.values() { p.terminal.lock().feed(b"\x1b[?2004h"); }
    a.paste("one\ntwo".into());
    assert!(a.paste_confirm().is_none());
    assert_eq!(writes(&mut a).len(), 2);
}

#[test]
fn untrimmed_trailing_enter_requires_confirmation_and_a_visible_empty_line() {
    for suffix in ["\r", "\n", "\r\n"] {
        let mut a = app();
        a.config.terminal.trim_whitespace_on_paste = false;
        a.paste(format!("one{suffix}"));
        let confirm = a.paste_confirm().unwrap();
        assert_eq!(confirm.reason, PasteReason::Multiline);
        assert!(confirm.lines().eq(["one", ""]));
        assert!(writes(&mut a).is_empty());
    }
}

#[test]
fn a_low_window_keeps_every_button_inside_and_counts_the_hidden_lines() {
    let mut a = app();
    a.paste((0..20).map(|i| format!("line {i}\x07\n")).collect());
    let confirm = a.paste_confirm().unwrap();
    assert_eq!(confirm.reason, PasteReason::Controls);
    for (content, lines) in [(Rect::new(0.0, 36.0, 404.0, 276.0), 4), (Rect::new(0.0, 36.0, 1184.0, 756.0), PREVIEW_LINES)] {
        let geo = geometry(content, 1.0, 18.0, confirm);
        assert_eq!((geo.lines, geo.remaining), (lines, 20 - lines));
        assert!(geo.preview.h >= (lines + 1) as f32 * 18.0);
        assert!(geo.frame.bottom() <= content.bottom());
        for button in &geo.buttons {
            assert!(button.y >= geo.preview.bottom() && button.bottom() <= content.bottom());
        }
    }
    let geo = geometry(Rect::new(0.0, 36.0, 404.0, 190.0), 1.0, 18.0, confirm);
    assert_eq!((geo.lines, geo.remaining), (0, 0));
    assert!(geo.buttons.iter().all(|b| b.bottom() <= 226.0));
}

#[test]
fn sizes_use_the_decimal_mark_of_the_interface_language() {
    let mut a = app();
    a.paste("x".repeat(29184));
    let confirm = a.paste_confirm().unwrap();
    assert!(confirm.size_details().contains("28.5 KB"));
    crate::i18n::set_language("ru");
    let details = confirm.size_details();
    crate::i18n::set_language("en");
    assert!(details.contains("28,5 КБ"), "{details}");
}
