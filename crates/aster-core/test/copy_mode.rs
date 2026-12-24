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
fn a_selection_keeps_its_first_and_last_cell_in_every_direction() {
    const TEXT: &str = "0123456789\r\nabcdefghij\r\nA界BCDEFGHI";
    for (keys, expected) in [
        ("v", "f"), ("vhh", "def"), ("vh", "ef"), ("vll", "fgh"), ("vl", "fg"), ("vhl", "f"), ("vhll", "fg"),
        ("vk", "56789\nabcdef"), ("vj", "fghij\nA界BCD"), ("vkhh", "3456789\nabcdef"), ("vkll", "789\nabcdef"), ("vkj", "f"),
        ("vb", "abcdef"), ("ve", "fghij"), ("v0", "abcdef"), ("v$", "fghij"),
        ("V", "abcdefghij\n"), ("Vk", "0123456789\nabcdefghij\n"), ("Vj", "abcdefghij\nA界BCDEFGHI\n"), ("Vkh", "0123456789\nabcdefghij\n"),
        ("^", "f"), ("^k", "5\nf"), ("^j", "f\nD"), ("^hh", "def"), ("^ll", "fgh"),
        ("^kh", "45\nef"), ("^kl", "56\nfg"), ("^jh", "ef\nCD"), ("^jl", "fg\nDE"), ("^jhhhh", "bcdef\n界BCD"),
    ] {
        let mut a = app(TEXT);
        a.run(Action::CopyMode);
        chars(&mut a, "gjlllll");
        for c in keys.chars() {
            if c == '^' { key(&mut a, Key::Char('V'), CTRL); } else { chars(&mut a, &c.to_string()); }
        }
        chars(&mut a, "y");
        assert_eq!(clipboard(&mut a), [expected], "{keys}");
    }
}

#[test]
fn a_backward_selection_includes_whole_wide_characters_and_blanks_copy_nothing() {
    for (start, keys, expected) in [("gll", "vh", "界"), ("gl", "vl", "界"), ("glll", "vhh", "界c"), ("glll", "vhhh", "b界c"), ("gj", "vk", "b界cd\nx"), ("gjl", "^k", "界\ny")] {
        let mut a = app("b界cd\r\nxyzw");
        a.run(Action::CopyMode);
        chars(&mut a, start);
        for c in keys.chars() {
            if c == '^' { key(&mut a, Key::Char('V'), CTRL); } else { chars(&mut a, &c.to_string()); }
        }
        chars(&mut a, "y");
        assert_eq!(clipboard(&mut a), [expected], "{start} {keys}");
    }
    let mut a = app("text");
    a.run(Action::CopyMode);
    chars(&mut a, "$llllvlly");
    assert_eq!(clipboard(&mut a), Vec::<String>::new());
    assert!(a.copy_mode.is_none());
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

fn framed() -> (App, aster_gfx::text::Gfx<crate::support::Mono>, PaneId) {
    let (mut a, g) = crate::support::first_frame();
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.take_effects();
    (a, g, pane)
}

fn rows(a: &App, pane: PaneId, range: std::ops::Range<usize>) {
    let text: String = range.map(|i| format!("row {i}\r\n")).collect();
    a.terminal(pane).unwrap().lock().feed(text.as_bytes());
}

#[test]
fn copy_mode_stays_on_its_text_while_output_scrolls() {
    for (keys, after, expected) in [("gjjjjj", "y", "row 5"), ("gVj", "jy", "row 0\nrow 1\nrow 2\n"), ("gjjv", "e", "row")] {
        let (mut a, mut g, pane) = framed();
        rows(&a, pane, 0..100);
        a.run(Action::CopyMode);
        chars(&mut a, keys);
        rows(&a, pane, 100..110);
        a.frame(&mut g, false);
        chars(&mut a, after);
        if after == "e" { chars(&mut a, "y"); }
        assert_eq!(clipboard(&mut a), [expected]);
    }
}

#[test]
fn copy_mode_follows_text_through_eviction_and_clamps_to_the_oldest_row() {
    for (more, line, selection) in [(30, "row 90", "row 90\nrow 91\n"), (200, "", "")] {
        for select in [false, true] {
            let (mut a, mut g, pane) = framed();
            let terminal = a.terminal(pane).unwrap().clone();
            let options = aster_vt::Options { scrollback: 50, ..terminal.lock().options().clone() };
            terminal.lock().set_options(options);
            rows(&a, pane, 0..100);
            a.run(Action::CopyMode);
            chars(&mut a, "?row 90");
            key(&mut a, Key::Enter, NONE);
            chars(&mut a, if select { "V" } else { "l" });
            rows(&a, pane, 100..100 + more);
            a.frame(&mut g, false);
            let oldest = { let vt = terminal.lock(); vt.row_text(vt.buffer_lines().0).0.trim_end().to_owned() };
            if select { chars(&mut a, "j"); }
            chars(&mut a, "y");
            let expected = match (line.is_empty(), select) {
                (false, false) => line.to_owned(),
                (false, true) => selection.to_owned(),
                (true, false) => oldest,
                (true, true) => format!("{oldest}\nrow {}\n", oldest[4..].parse::<usize>().unwrap() + 1),
            };
            assert_eq!(clipboard(&mut a), [expected], "more={more} select={select}");
        }
    }
}

#[test]
fn copy_mode_and_its_selection_stay_on_their_text_after_a_resize() {
    for (width, height) in [(520, 700), (1600, 700), (1000, 300), (1000, 1100), (520, 300)] {
        for select in [false, true] {
            let (mut a, mut g, pane) = framed();
            let text: String = (0..80).map(|i| format!("{}界 target{i} {}\r\n", "x".repeat(70 + i % 7), "tail ".repeat(20))).collect();
            a.terminal(pane).unwrap().lock().feed(text.as_bytes());
            a.run(Action::CopyMode);
            chars(&mut a, "?target40");
            key(&mut a, Key::Enter, NONE);
            if select { chars(&mut a, "v"); }
            a.set_viewport(width, height, 1.0);
            a.frame(&mut g, false);
            chars(&mut a, if select { "ey" } else { "vey" });
            assert_eq!(clipboard(&mut a), ["target40"], "{width}x{height} select={select}");
        }
    }
}

#[test]
fn a_resize_that_clears_a_wrapped_prompt_keeps_the_copy_cursor() {
    let (mut a, mut g, pane) = framed();
    rows(&a, pane, 0..60);
    a.terminal(pane).unwrap().lock().feed(format!("\x1b]133;A;redraw=1\x07$ \x1b]133;B\x07{}", "long input ".repeat(40)).as_bytes());
    a.run(Action::CopyMode);
    chars(&mut a, "?row 50");
    key(&mut a, Key::Enter, NONE);
    a.set_viewport(520, 700, 1.0);
    a.frame(&mut g, false);
    chars(&mut a, "y");
    assert_eq!(clipboard(&mut a), ["row 50"]);
}

#[test]
fn clearing_the_history_keeps_the_copy_cursor_on_its_visible_row() {
    let (mut a, mut g, pane) = framed();
    let bottom = a.panes[&pane].size.rows;
    rows(&a, pane, 0..100);
    a.run(Action::CopyMode);
    a.frame(&mut g, false);
    rows(&a, pane, 200..203);
    a.frame(&mut g, false);
    let line = a.copy_mode.unwrap().line;
    a.terminal(pane).unwrap().lock().feed(b"\x1b[3J");
    a.frame(&mut g, false);
    assert_eq!(a.copy_mode.unwrap().line, line);
    assert!(line < bottom as i32 - 1);
}

#[test]
fn copy_mode_leaves_text_to_the_palette_and_search() {
    let mut a = app("text here");
    a.run(Action::CopyMode);
    let mode = a.copy_mode;
    a.run(Action::CommandSelector);
    crate::support::typed(&mut a, "zoom");
    assert_eq!(a.overlay.as_ref().unwrap().query, "zoom");
    assert_eq!(a.copy_mode, mode);
    key(&mut a, Key::Escape, NONE);
    assert!(a.overlay.is_none());
    assert_eq!(a.copy_mode, mode);
    a.open_search();
    crate::support::typed(&mut a, "here");
    assert_eq!(a.search.as_ref().unwrap().query, "here");
    assert_eq!(a.copy_mode, mode);
    key(&mut a, Key::Escape, NONE);
    assert!(a.search.is_none());
    key(&mut a, Key::Home, NONE);
    assert_eq!(a.copy_mode.unwrap().col, 0);
}

#[test]
fn escape_and_arrows_reach_the_layer_above_copy_mode() {
    let mut a = app("text here");
    a.run(Action::CopyMode);
    let mode = a.copy_mode;
    a.close_confirm = Some(crate::close::CloseConfirm { target: crate::close::CloseTarget::Window, programs: vec!["x".into()], ssh: false, button: 1, heading: Vec::new(), opened_at: a.clock() });
    key(&mut a, Key::Escape, NONE);
    assert!(a.close_confirm.is_none());
    a.open_tab_menu(0, 40.0, 40.0);
    key(&mut a, Key::Down, NONE);
    assert!(a.menu.as_ref().unwrap().selected.is_some());
    key(&mut a, Key::Escape, NONE);
    assert!(a.menu.is_none());
    a.run(Action::RenameTab);
    crate::support::typed(&mut a, "logs");
    key(&mut a, Key::Enter, NONE);
    assert!(a.tab_title(0).ends_with("logs"));
    assert_eq!(a.copy_mode, mode);
}

#[test]
fn leaving_the_tab_ends_copy_mode_and_key_tables_work() {
    let mut a = app("text here");
    a.set_config(Config::parse("[key-tables.panes]\nnew-tab = ['X']\n").unwrap());
    a.on_event(Event::Focus(true));
    a.run(Action::CopyMode);
    a.open_default_tab();
    let count = a.tabs.len();
    a.run(Action::ActivateKeyTable("panes".into()));
    key(&mut a, Key::Char('X'), NONE);
    assert_eq!(a.tabs.len(), count + 1);
    a.activate(0);
    assert!(a.copy_mode.is_none());
}

#[test]
fn a_floating_pane_ends_copy_mode_below_it() {
    let mut a = app("text here");
    a.run(Action::CopyMode);
    a.run(Action::ToggleFloating);
    a.on_event(Event::Timer);
    assert!(a.visible_floating().is_some());
    assert!(a.copy_mode.is_none());
}
