use super::*;
use crate::app::Effect;
use crate::config::Config;
use crate::input::Event;
use crate::support::{press, ready};

fn focused(config: Config) -> App {
    let mut app = ready(config);
    app.on_event(Event::Focus(true));
    app.take_effects();
    app
}

fn written(app: &mut App) -> Vec<Vec<u8>> {
    app.take_effects().into_iter().filter_map(|effect| match effect {
        Effect::Write { bytes, .. } => Some(bytes),
        _ => None,
    }).collect()
}

#[test]
fn escape_stops_a_running_paste_and_only_the_next_one_reaches_the_program() {
    let mut config = Config::default();
    config.terminal.warn_on_multiline_paste = false;
    config.terminal.large_paste_warning_kib = 0;
    let mut app = focused(config);
    app.paste("line\r\n".repeat(20_000));
    let job = app.take_effects().into_iter().find_map(|effect| match effect {
        Effect::StreamPaste { job, .. } => Some(job),
        _ => None,
    }).unwrap();
    press(&mut app, Key::Escape, Mods::NONE);
    app.on_event(Event::Char('\u{1b}'));
    assert!(written(&mut app).is_empty());
    let mut sent = Vec::new();
    job.send(&mut sent).unwrap();
    assert!(sent.is_empty());
    press(&mut app, Key::Escape, Mods::NONE);
    assert_eq!(written(&mut app), [b"\x1b"]);
}

#[test]
fn a_key_released_over_a_menu_is_not_reported_to_the_program() {
    for menu in [false, true] {
        let mut app = focused(Config::default());
        app.focused_terminal().unwrap().lock().feed(b"\x1b[>3u");
        press(&mut app, Key::Up, Mods::NONE);
        assert_eq!(written(&mut app), [b"\x1b[A"]);
        if menu { app.open_overlay(crate::overlay::OverlayKind::Commands); }
        app.on_event(Event::Key { key: Key::Up, mods: Mods::NONE, pressed: false });
        let expected: &[&[u8]] = if menu { &[] } else { &[b"\x1b[1;1:3A"] };
        assert_eq!(written(&mut app), expected);
    }
}

#[test]
fn text_without_a_key_press_reaches_the_program_once_the_key_table_has_expired() {
    let mut app = focused(Config::parse("[key-tables.hold]\ntimeout-ms = 60000\n").unwrap());
    app.run(Action::ActivateKeyTable("hold".into()));
    app.on_event(Event::Char('a'));
    assert!(written(&mut app).is_empty());
    app.key_table.as_mut().unwrap().deadline = Some(app.clock());
    app.on_event(Event::Char('b'));
    assert_eq!(written(&mut app), [b"b"]);
}
