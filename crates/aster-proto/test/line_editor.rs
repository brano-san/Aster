use super::*;

#[test]
fn arrows_home_end_and_delete_accept_csi_and_ss3_across_packets() {
    for intro in [b"\x1b[".as_slice(), b"\x1bO"] {
        let mut editor = Editor::new(false);
        for &byte in "a界🙂".as_bytes() { editor.feed(&[byte]); }
        editor.feed(intro);
        editor.feed(b"D");
        editor.feed(intro);
        editor.feed(b"3~");
        assert_eq!(editor.line, "a界");
        editor.feed(intro);
        editor.feed(b"H");
        editor.feed(intro);
        editor.feed(b"C");
        editor.feed(b"X");
        editor.feed(intro);
        editor.feed(b"F");
        editor.feed(b"\x7f");
        assert_eq!(editor.feed(b"\r").send, b"aX\r");
    }
}

#[test]
fn control_keys_edit_both_sides_of_the_cursor() {
    let mut editor = Editor::new(false);
    editor.feed(b"one two  three\x05\x17");
    assert_eq!(editor.line, "one two  ");
    editor.feed(b"\x17");
    assert_eq!(editor.line, "one ");
    editor.feed(b"\x01!\x15");
    assert_eq!(editor.line, "one ");
    editor.feed(b"\x1b[C\x0b");
    assert_eq!(editor.line, "o");
    editor.feed(b"\x08");
    assert!(editor.line.is_empty());
    assert_eq!(editor.feed(b"abort\x03").send, [3]);
    assert!(editor.line.is_empty());
}

#[test]
fn history_is_bounded_and_restores_the_unsent_draft_and_cursor() {
    let mut editor = Editor::new(false);
    for n in 0..105 { editor.feed(format!("{n}\r").as_bytes()); }
    editor.feed(b"draft\x1b[D\x1b[A");
    assert_eq!(editor.line, "104");
    for _ in 0..120 { editor.feed(b"\x1bOA"); }
    assert_eq!(editor.line, "5");
    for _ in 0..101 { editor.feed(b"\x1bOB"); }
    assert_eq!(editor.line, "draft");
    assert_eq!(editor.cursor, 4);
}

#[test]
fn incoming_device_fragments_preserve_the_editor_and_hex_prompt() {
    let mut editor = Editor::new(true);
    editor.feed(b"fa\x1b[D");
    assert_eq!(editor.device_output(b"rea".to_vec(), aster_vt::character_width), b"\r\x1b[Krea\r\n\rhex> fa\x1b[K\rhex> f");
    assert_eq!(editor.device_output(b"dy\r\n".to_vec(), aster_vt::character_width), b"\r\x1b[K\x1b[A\r\x1b[3Cdy\r\n\rhex> fa\x1b[K\rhex> f");
    assert_eq!(editor.feed(b"\r").send, [0xfa]);
}

#[test]
fn partial_device_lines_resume_above_the_prompt_after_scrolling() {
    let mut vt = aster_vt::Terminal::new(aster_vt::Size::new(24, 4), Default::default(), std::sync::Arc::new(|_| {}));
    let mut editor = Editor::new(false);
    vt.feed(b"one\r\ntwo\r\nthree\r\n");
    vt.feed(&editor.feed(b"draft\x1b[D").echo);
    for chunk in ["abc", "\x1b[34m界\x1b[0m", "def", "!\r\npq", "rs"] {
        for byte in chunk.bytes() { vt.feed(&editor.device_output(vec![byte], aster_vt::character_width)); }
    }
    assert_eq!(vt.tail_lines(4), ["three", "abc界def!", "pqrs", "> draft"]);
    assert_eq!(editor.cursor, 4);
}

#[test]
fn readline_append_echo_is_linear() {
    let mut editor = Editor::new(false);
    let bytes = [b'x'; 16384];
    let echo: usize = (0..256).map(|_| editor.feed(&bytes).echo.len()).sum();
    let len = 256 * bytes.len();
    assert_eq!(echo, len + 6);
    assert_eq!(editor.cursor, len);
    let submitted = editor.feed(b"\r");
    assert_eq!(&submitted.send[..len], vec![b'x'; len]);
    assert_eq!(&submitted.send[len..], b"\r");
    assert!(editor.history.is_empty());
    assert_eq!(editor.line.capacity(), 0);
}

#[test]
fn echo_restores_prompt_after_edits_and_split_wide_input() {
    for hex in [true, false] {
        let mut editor = Editor::new(hex);
        editor.feed(b"a");
        let glyph = "界".as_bytes();
        assert!(editor.feed(&glyph[..1]).echo.is_empty());
        assert_eq!(editor.feed(&glyph[1..]).echo, glyph);
        assert!(editor.feed(b"\x1b[D!").echo.starts_with(b"\r"));
        assert_eq!(editor.line, "a!界");
        editor.feed(b"\x05");
        let restored = editor.device_output(b"ok\r\n".to_vec(), aster_vt::character_width);
        assert!(restored.ends_with("a!界\x1b[K".as_bytes()));
        assert_eq!(editor.feed(b"b").echo, b"b");
    }
}

#[test]
fn history_evicts_whole_entries_at_the_byte_limit() {
    let mut editor = Editor::new(false);
    for letter in b"abc" {
        editor.feed(&vec![*letter; HISTORY_BYTES / 2]);
        editor.feed(b"\r");
    }
    assert_eq!(editor.history_bytes, HISTORY_BYTES);
    assert_eq!(editor.history.len(), 2);
    assert!(editor.history.front().unwrap().starts_with('b'));
}
