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
