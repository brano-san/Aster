use super::*;
use crate::{config::Config, input::Mods, keymap::Action, profile::Profile};

#[test]
fn rewind_copies_the_frozen_screen_and_never_sends_navigation_to_the_program() {
    let mut a = App::new(Config::default(), vec![Profile::new("shell", "Shell", "sh", &[])], true, None, Arc::new(|| {}));
    a.open_default_tab();
    let live = a.focused_terminal().unwrap();
    live.lock().feed(b"\x1b[?1049hfirst");
    a.run(Action::RewindScreen);
    live.lock().feed(b" later");
    a.take_effects();
    for (key, mods) in [(Key::Left, Mods::NONE), (Key::Char('C'), Mods { ctrl: true, ..Mods::NONE }), (Key::Escape, Mods::NONE)] {
        a.on_event(Event::Key { key, mods, pressed: true });
    }
    let effects = a.take_effects();
    assert!(effects.iter().any(|e| matches!(e, Effect::SetClipboard(text) if text.contains("first") && !text.contains("later"))));
    assert!(!effects.iter().any(|e| matches!(e, Effect::Write { .. })));
    assert!(a.rewind.is_none());
    assert!(live.lock().screen_text().contains("first later"));
}

#[test]
fn rewind_copies_a_key_without_its_first_line_masked() {
    let mut a = App::new(Config::default(), vec![Profile::new("shell", "Shell", "sh", &[])], true, None, Arc::new(|| {}));
    a.apply_setting("privacy.mask-secrets", "screen-and-copies".into());
    a.open_default_tab();
    let live = a.focused_terminal().unwrap();
    let body: String = (0..10).map(|i| format!("{i}MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcw\r\n")).collect();
    live.lock().feed(format!("\x1b[?1049h{body}-----END PRIVATE KEY-----\r\nREADME").as_bytes());
    a.run(Action::RewindScreen);
    a.take_effects();
    a.on_event(Event::Key { key: Key::Char('C'), mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true });
    let copied = a.take_effects().into_iter().find_map(|e| if let Effect::SetClipboard(text) = e { Some(text) } else { None }).unwrap();
    assert!(!copied.contains("MIIEvQ") && copied.contains("README"), "{copied}");
}

#[test]
fn rewind_copies_a_key_whose_first_line_is_wrapped_masked() {
    let mut a = App::new(Config::default(), vec![Profile::new("shell", "Shell", "sh", &[])], true, None, Arc::new(|| {}));
    a.apply_setting("privacy.mask-secrets", "screen-and-copies".into());
    a.open_default_tab();
    let live = a.focused_terminal().unwrap();
    let body: String = (0..10).map(|i| format!("{i}MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj\r\n")).collect();
    for label in ["PRIVATE KEY", "OPENSSH PRIVATE KEY", "ENCRYPTED PRIVATE KEY"] { for cols in 20..=40 {
        live.lock().resize(aster_vt::Size::new(cols, 60));
        live.lock().feed(format!("\x1b[?1049l\x1b[?1049h\x1b[H$ cat key\r\n-----BEGIN {label}-----\r\n{body}-----END {label}-----\r\nREADME").as_bytes());
        a.run(Action::RewindScreen);
        a.take_effects();
        a.on_event(Event::Key { key: Key::Char('C'), mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true });
        let copied = a.take_effects().into_iter().find_map(|e| if let Effect::SetClipboard(text) = e { Some(text) } else { None }).unwrap();
        assert!(!copied.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word.len() > 16), "{label} {cols}\n{copied}");
        assert!(copied.starts_with("$ cat key\n") && copied.ends_with("\nREADME"), "{label} {cols}\n{copied}");
        a.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
    } }
}
