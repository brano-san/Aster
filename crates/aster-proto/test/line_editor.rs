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
