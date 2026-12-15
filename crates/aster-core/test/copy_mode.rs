use super::*;
use crate::config::Config;
use crate::input::Event;
use crate::keymap::Action;
use crate::profile::Profile;
use std::sync::Arc;

const NONE: Mods = Mods::NONE;
const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false, meta: false };

fn app(text: &str) -> App {
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    {
        let terminal = a.terminal(pane).unwrap();
        let mut t = terminal.lock();
        t.resize(aster_vt::Size::new(30, 5));
        t.feed(text.as_bytes());
    }
    a.take_effects();
    a
}

fn key(a: &mut App, key: Key, mods: Mods) {
    a.on_event(Event::Key { key, mods, pressed: true });
}

fn chars(a: &mut App, text: &str) {
    for c in text.chars() {
        let k = match c {
            ' ' => Key::Space,
            c => Key::Char(c.to_ascii_uppercase()),
        };
        a.on_event(Event::Key { key: k, mods: Mods { shift: c.is_ascii_uppercase(), ..NONE }, pressed: true });
        a.on_event(Event::Char(c));
    }
}

fn clipboard(a: &mut App) -> Vec<String> {
    a.take_effects().into_iter().filter_map(|e| if let Effect::SetClipboard(text) = e { Some(text) } else { None }).collect()
}

fn writes(a: &mut App) -> usize {
    a.take_effects().iter().filter(|e| matches!(e, Effect::Write { .. })).count()
}

#[test]
fn the_shortcut_starts_at_the_terminal_cursor_and_keys_do_not_reach_the_shell() {
    let mut a = app("one two\r\nthree");
    key(&mut a, Key::Space, Mods { ctrl: true, shift: true, alt: false, meta: false });
    let mode = a.copy_mode.unwrap();
    assert_eq!((mode.line, mode.col), (1, 5));
    chars(&mut a, "hjkl");
    assert_eq!(writes(&mut a), 0);
    key(&mut a, Key::Escape, NONE);
    assert!(a.copy_mode.is_none());
}

#[test]
fn words_lines_and_ends_move_the_cursor() {
    let mut a = app("alpha beta_2 gamma\r\nnext line");
    a.run(Action::CopyMode);
    chars(&mut a, "k0");
    assert_eq!(a.copy_mode.map(|m| (m.line, m.col)), Some((0, 0)));
    chars(&mut a, "w");
    assert_eq!(a.copy_mode.unwrap().col, 6);
    chars(&mut a, "ww");
    assert_eq!(a.copy_mode.map(|m| (m.line, m.col)), Some((1, 0)));
    chars(&mut a, "b");
    assert_eq!(a.copy_mode.map(|m| (m.line, m.col)), Some((0, 13)));
    chars(&mut a, "$");
    assert_eq!(a.copy_mode.unwrap().col, 17);
    key(&mut a, Key::Home, NONE);
    assert_eq!(a.copy_mode.unwrap().col, 0);
}

#[test]
fn a_character_selection_is_copied_and_ends_the_mode() {
    let mut a = app("alpha beta gamma");
    a.run(Action::CopyMode);
    chars(&mut a, "0wv");
    chars(&mut a, "llll");
    chars(&mut a, "y");
    let effects = a.take_effects();
    assert!(effects.iter().any(|e| matches!(e, Effect::SetClipboard(text) if text == "beta ")));
    assert!(effects.iter().any(|e| matches!(e, Effect::SetPrimarySelection(text) if text == "beta ")));
    assert!(a.copy_mode.is_none());
}

#[test]
fn line_and_block_selections_and_the_line_fallback() {
    let mut a = app("abc def\r\nghi jkl\r\nmno");
    a.run(Action::CopyMode);
    chars(&mut a, "gV");
    chars(&mut a, "j");
    key(&mut a, Key::Enter, NONE);
    assert_eq!(clipboard(&mut a), ["abc def\nghi jkl\n"]);
    a.run(Action::CopyMode);
    chars(&mut a, "g");
    key(&mut a, Key::Char('V'), CTRL);
    chars(&mut a, "jl");
    chars(&mut a, "y");
    assert_eq!(clipboard(&mut a), ["ab\ngh"]);
    a.run(Action::CopyMode);
    chars(&mut a, "y");
    assert_eq!(clipboard(&mut a), ["mno"]);
}

#[test]
fn moving_above_the_screen_scrolls_the_history() {
    let text: String = (0..20).map(|i| format!("row {i}\r\n")).collect();
    let mut a = app(&text);
    a.run(Action::CopyMode);
    chars(&mut a, "g");
    let pane = a.focused_pane().unwrap();
    assert!(a.terminal(pane).unwrap().lock().display_offset() > 0);
    assert_eq!(a.copy_mode.unwrap().line, a.terminal(pane).unwrap().lock().buffer_lines().0);
    chars(&mut a, "G");
    assert_eq!(a.terminal(pane).unwrap().lock().display_offset(), 0);
}

#[test]
fn closing_or_leaving_the_pane_ends_the_mode() {
    let mut a = app("text");
    a.run(Action::CopyMode);
    let pane = a.focused_pane().unwrap();
    a.release_pane(pane);
    assert!(a.copy_mode.is_none());
}

#[test]
fn matching_brackets_follow_nested_pairs_in_both_directions_across_lines() {
    let mut a = app("((foo)\r\n<[]> )");
    a.run(Action::CopyMode);
    chars(&mut a, "g%");
    assert_eq!(a.copy_mode.map(|m| (m.line, m.col)), Some((1, 5)));
    chars(&mut a, "%");
    assert_eq!(a.copy_mode.map(|m| (m.line, m.col)), Some((0, 0)));
    chars(&mut a, "j%");
    assert_eq!(a.copy_mode.unwrap().col, 3);
}

#[test]
fn word_ends_distinguish_punctuation_and_whitespace() {
    let mut a = app("abc::def ghi\r\nxyz");
    a.run(Action::CopyMode);
    chars(&mut a, "ge");
    assert_eq!(a.copy_mode.unwrap().col, 2);
    chars(&mut a, "e");
    assert_eq!(a.copy_mode.unwrap().col, 4);
    chars(&mut a, "0E");
    assert_eq!(a.copy_mode.unwrap().col, 7);
    chars(&mut a, "Ee");
    assert_eq!(a.copy_mode.map(|m| (m.line, m.col)), Some((1, 2)));
}

#[test]
fn selection_search_repeats_reverses_wraps_and_cancels() {
    let mut a = app(".foo foo\r\nend");
    a.run(Action::CopyMode);
    chars(&mut a, "gv/foo");
    key(&mut a, Key::Enter, NONE);
    assert_eq!(a.copy_mode.unwrap().col, 1);
    chars(&mut a, "n");
    assert_eq!(a.copy_mode.unwrap().col, 5);
    chars(&mut a, "N?unused");
    key(&mut a, Key::Escape, NONE);
    assert_eq!(a.copy_mode.unwrap().col, 1);
    chars(&mut a, "?foo");
    key(&mut a, Key::Enter, NONE);
    assert_eq!(a.copy_mode.unwrap().col, 5);
    chars(&mut a, "ny");
    assert_eq!(clipboard(&mut a), [".f"]);
}

#[test]
fn percent_finds_the_next_bracket_on_the_cursor_line() {
    let mut a = app("before (one)\r\nnext");
    a.run(Action::CopyMode);
    chars(&mut a, "g%");
    assert_eq!(a.copy_mode.map(|m| (m.line, m.col)), Some((0, 11)));
}

#[test]
fn unchanged_missing_copy_query_scans_once_and_invalidates_on_motion_output_and_query() {
    let mut a = app("line one\r\nline two");
    a.run(Action::CopyMode);
    chars(&mut a, "g/missing");
    REPEAT_SCANS.set(0);
    key(&mut a, Key::Enter, NONE);
    for _ in 0..31 { a.copy_mode_repeat(false); }
    assert_eq!(REPEAT_SCANS.get(), 1);
    chars(&mut a, "l");
    a.copy_mode_repeat(false);
    assert_eq!(REPEAT_SCANS.get(), 2);
    a.focused_terminal().unwrap().lock().feed(b"\r\nmissing");
    a.copy_mode_repeat(false);
    assert_eq!(REPEAT_SCANS.get(), 3);
    assert_eq!(a.copy_mode.unwrap().line, 2);
    chars(&mut a, "/line");
    key(&mut a, Key::Enter, NONE);
    assert_eq!(a.copy_mode.unwrap().line, 0);
}

#[test]
fn copy_search_cursor_matches_direct_navigation_across_chunks_and_on_replacement() {
    let mut a = app(&("first\r\n".to_owned() + &"q".repeat(18_000) + "界hit\r\nlast"));
    a.run(Action::CopyMode);
    let terminal = a.focused_terminal().unwrap();
    for (backwards, query) in [(true, "first"), (false, "界hit"), (true, "last"), (false, "first")] {
        let start = a.copy_mode.unwrap();
        let expected = terminal.lock().selection_search(query, start.line, start.col, backwards).unwrap();
        chars(&mut a, if backwards { "?" } else { "/" });
        chars(&mut a, query);
        key(&mut a, Key::Enter, NONE);
        let mode = a.copy_mode.unwrap();
        assert_eq!((mode.line, mode.col), (expected.line.0, expected.column.0), "{query}");
    }
}
