use super::*;
use crate::config::Config;
use crate::input::{Event, Key, Mods};
use crate::paste::PasteButton;
use crate::profile::Profile;
use std::sync::Arc;

fn app_with(config: &str) -> App {
    let mut a = App::new(Config::parse(config).unwrap(), vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    a.chrome = a.tab_chrome();
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.take_effects();
    a
}

fn clipboard(a: &mut App) -> Vec<String> {
    a.take_effects().into_iter().filter_map(|e| if let Effect::SetClipboard(text) = e { Some(text) } else { None }).collect()
}

fn key(a: &mut App, k: Key) {
    a.on_event(Event::Key { key: k, mods: Mods::NONE, pressed: true });
}

fn write(a: &mut App, pane: PaneId, text: &str) {
    a.program_clipboard_write(pane, text.to_owned());
}

#[test]
fn clipboard_reads_require_separate_session_consent_and_ignore_stale_replies() {
    let mut a = app_with("");
    let pane = a.focused_pane().unwrap();
    let generation = a.panes[&pane].generation;
    a.terminal(pane).unwrap().lock().feed(b"\x1b]52;c;?\x1b\\");
    a.woken();
    assert_eq!(a.paste_confirm().unwrap().reason, PasteReason::ClipboardRead);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::RequestTargetedPaste(_))));
    key(&mut a, Key::Left);
    key(&mut a, Key::Enter);
    let read = a.take_effects().into_iter().find_map(|e| if let Effect::RequestTargetedPaste(target) = e { Some(target) } else { None }).unwrap();
    a.on_event(read.event("sample".into()));
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write {pane: id, bytes} if *id == pane && bytes == b"\x1b]52;c;c2FtcGxl\x1b\\")));
    a.program_clipboard_read(pane, generation, b'p', true);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::RequestPrimaryPaste(_))));
    a.panes.get_mut(&pane).unwrap().generation += 1;
    a.on_event(read.event("old".into()));
    assert!(a.take_effects().is_empty());
    a.program_clipboard_read(pane, generation + 1, b'c', false);
    key(&mut a, Key::Enter);
    a.program_clipboard_read(pane, generation + 1, b'c', false);
    assert!(a.paste_confirm().is_none());
    assert!(a.take_effects().is_empty());
    a.config.terminal.clipboard_read = ClipboardRead::Allow;
    a.program_clipboard_read(pane, generation + 1, b'c', false);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::RequestTargetedPaste(_))));
    a.config.terminal.clipboard_read = ClipboardRead::Off;
    a.program_clipboard_read(pane, generation + 1, b'c', false);
    assert!(a.take_effects().is_empty());
}

#[test]
fn decisions_follow_the_policy_and_the_size_cap() {
    assert_eq!(decide(ClipboardWrite::Allow, false, 10), Decision::Write);
    assert_eq!(decide(ClipboardWrite::Deny, true, 10), Decision::Drop);
    assert_eq!(decide(ClipboardWrite::Ask, false, 10), Decision::Ask);
    assert_eq!(decide(ClipboardWrite::Ask, true, 10), Decision::Write);
    assert_eq!(decide(ClipboardWrite::Allow, false, MAX_BYTES + 1), Decision::TooLarge);
    assert_eq!(decide(ClipboardWrite::Ask, true, MAX_BYTES), Decision::Write);
}

#[test]
fn allow_writes_at_once_and_deny_drops() {
    let mut a = app_with("");
    let pane = a.focused_pane().unwrap();
    write(&mut a, pane, "hello");
    assert_eq!(clipboard(&mut a), ["hello"]);
    let mut a = app_with("[terminal]\nclipboard-write = \"deny\"");
    let pane = a.focused_pane().unwrap();
    write(&mut a, pane, "hello");
    assert!(clipboard(&mut a).is_empty());
    assert!(a.paste_confirm().is_none());
}

#[test]
fn ask_waits_for_the_user_and_allow_writes_once() {
    let mut a = app_with("[terminal]\nclipboard-write = \"ask\"");
    let pane = a.focused_pane().unwrap();
    write(&mut a, pane, "secret\x1b");
    assert!(clipboard(&mut a).is_empty());
    let confirm = a.paste_confirm().unwrap();
    assert_eq!(confirm.buttons, [PasteButton::Allow, PasteButton::AllowPane, PasteButton::Deny]);
    assert_eq!(confirm.lines().collect::<Vec<_>>(), ["secret\u{241b}"]);
    key(&mut a, Key::Enter);
    assert_eq!(clipboard(&mut a), ["secret\x1b"]);
    write(&mut a, pane, "again");
    assert!(clipboard(&mut a).is_empty());
    assert!(a.paste_confirm().is_some());
}

#[test]
fn escape_denies_and_a_newer_write_replaces_the_pending_one() {
    let mut a = app_with("[terminal]\nclipboard-write = \"ask\"");
    let pane = a.focused_pane().unwrap();
    write(&mut a, pane, "first");
    write(&mut a, pane, "second");
    assert_eq!(a.paste_confirm().unwrap().text, "second");
    key(&mut a, Key::Escape);
    assert!(a.paste_confirm().is_none());
    assert!(clipboard(&mut a).is_empty());
}

#[test]
fn always_for_this_pane_is_remembered_until_the_pane_closes() {
    let mut a = app_with("[terminal]\nclipboard-write = \"ask\"");
    let pane = a.focused_pane().unwrap();
    write(&mut a, pane, "one");
    key(&mut a, Key::Right);
    key(&mut a, Key::Enter);
    assert_eq!(clipboard(&mut a), ["one"]);
    write(&mut a, pane, "two");
    assert_eq!(clipboard(&mut a), ["two"]);
    a.release_pane(pane);
    assert!(!a.clipboard_writes.allowed.contains(&pane));
}

#[test]
fn closing_the_pane_drops_its_pending_request() {
    let mut a = app_with("[terminal]\nclipboard-write = \"ask\"");
    let pane = a.focused_pane().unwrap();
    write(&mut a, pane, "one");
    assert!(a.paste_confirm().is_some());
    a.release_pane(pane);
    assert!(a.paste_confirm().is_none());
    assert!(clipboard(&mut a).is_empty());
}

#[test]
fn a_profile_overrides_the_global_policy() {
    let mut a = app_with("[terminal]\nclipboard-write = \"deny\"");
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().profile.clipboard_write = Some(ClipboardWrite::Allow);
    write(&mut a, pane, "ok");
    assert_eq!(clipboard(&mut a), ["ok"]);
}

#[test]
fn osc_52_events_go_through_the_policy() {
    let mut a = app_with("[terminal]\nclipboard-write = \"ask\"");
    let pane = a.focused_pane().unwrap();
    a.terminal(pane).unwrap().lock().feed(b"\x1b]52;c;aGVsbG8=\x07");
    a.woken();
    assert!(clipboard(&mut a).is_empty());
    assert_eq!(a.paste_confirm().unwrap().text, "hello");
}

#[test]
fn oversized_reads_reply_with_an_empty_selection_and_original_terminator() {
    let mut a = app_with("");
    let pane = a.focused_pane().unwrap();
    let generation = a.panes[&pane].generation;
    for (selection, bell, expected) in [(b'c', false, b"\x1b]52;c;\x1b\\".as_slice()), (b'p', true, b"\x1b]52;p;\x07")] {
        a.finish_program_read(pane, generation, selection, bell, "x".repeat(MAX_BYTES + 1));
        assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write {pane: id, bytes} if *id == pane && bytes == expected)));
    }
}
