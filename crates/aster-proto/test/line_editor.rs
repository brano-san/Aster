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
        assert_eq!(editor.line.as_str(), "a界");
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
    assert_eq!(editor.line.as_str(), "one two  ");
    editor.feed(b"\x17");
    assert_eq!(editor.line.as_str(), "one ");
    editor.feed(b"\x01!\x15");
    assert_eq!(editor.line.as_str(), "one ");
    editor.feed(b"\x1b[C\x0b");
    assert_eq!(editor.line.as_str(), "o");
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
    assert_eq!(editor.line.as_str(), "104");
    for _ in 0..120 { editor.feed(b"\x1bOA"); }
    assert_eq!(editor.line.as_str(), "5");
    for _ in 0..101 { editor.feed(b"\x1bOB"); }
    assert_eq!(editor.line.as_str(), "draft");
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
    assert_eq!(editor.history.back().unwrap().len(), len);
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
        assert_eq!(editor.line.as_str(), "a!界");
        editor.feed(b"\x05");
        let restored = editor.device_output(b"ok\r\n".to_vec(), aster_vt::character_width);
        assert!(restored.ends_with("a!界\x1b[K".as_bytes()));
        assert_eq!(editor.feed(b"b").echo, b"b");
    }
}

#[test]
fn cancelling_a_recalled_command_releases_an_erased_large_draft() {
    let mut editor = Editor::new(false);
    editor.feed(b"remember\r");
    editor.feed(&vec![b'a'; 2 * 1024 * 1024]);
    editor.feed(b"\x15\x1b[A");
    assert!(editor.draft.0.is_empty());
    editor.feed(b"\x03");
    println!("retained_draft_bytes={}", editor.draft.0.capacity());
    assert_eq!(editor.draft.0.capacity(), 0);
}

#[test]
fn history_evicts_whole_commands_by_capacity_and_keeps_a_large_latest_entry() {
    let mut editor = Editor::new(false);
    for i in 0..24 {
        let mut line = format!("cmd{i}");
        line.push_str(&"x".repeat(2 * 1024 * 1024 - line.len()));
        line.shrink_to_fit();
        editor.line = Arc::new(line);
        editor.feed_echo(b"\r");
    }
    assert_eq!(editor.history_bytes, HISTORY_CAPACITY);
    assert_eq!(editor.history.len(), 8);
    assert!(editor.history.front().unwrap().starts_with("cmd16"));
    let size = 20 * 1024 * 1024;
    editor.line = Arc::new("x".repeat(size));
    editor.feed_echo(b"\r");
    assert_eq!(editor.history.len(), 1);
    assert_eq!(editor.feed_echo(b"\x1b[A\r").0.len(), size + 1);
    editor.feed(b"small\r");
    assert_eq!(editor.history.len(), 1);
    assert_eq!(editor.history.front().unwrap().as_str(), "small");
}

#[test]
fn history_retains_the_last_hundred_distinct_submissions() {
    let mut editor = Editor::new(false);
    for n in 0..103 { editor.feed(format!("{n}\r").as_bytes()); }
    assert_eq!(editor.history.len(), 100);
    assert_eq!(editor.history.front().unwrap().as_str(), "3");
    assert_eq!(editor.history.back().unwrap().as_str(), "102");
}

#[test]
fn large_history_repeats_the_last_command_in_both_modes() {
    for hex in [false, true] {
        let mut editor = Editor::new(hex);
        editor.feed(b"aa\r");
        editor.feed(&vec![b'b'; 1024 * 1024 + 2]);
        let submitted = editor.feed(b"\r").send;
        let recalled = editor.feed(b"\x1b[A\r").send;
        assert_eq!(recalled.len(), submitted.len());
        assert!(recalled == submitted);
    }
}

#[test]
fn ignored_controls_keep_long_paste_echo_linear() {
    let mut packet = vec![b'a'; 16384];
    packet[8192] = b'\t';
    for hex in [false, true] {
        let mut editor = Editor::new(hex);
        let mut bytes = 0;
        for _ in 0..128 {
            let result = editor.feed(&packet);
            assert!(result.send.is_empty());
            bytes += result.echo.len();
        }
        let len = 128 * (packet.len() - 1);
        assert_eq!(bytes, len + editor.prompt().len() + 4);
        assert!(editor.feed(b"\t").echo.is_empty());
        assert_eq!(editor.feed(b"b\t\x7f").echo.len(), len + editor.prompt().len() + 4);
        let result = editor.feed(b"\r");
        if hex {
            assert_eq!(result.send, vec![0xaa; len / 2]);
        } else {
            assert_eq!(result.send, [vec![b'a'; len], vec![b'\r']].concat());
        }
    }
}

#[test]
fn history_after_erased_paste() {
    let mut editor = Editor::new(false);
    editor.feed(b"alpha\rbeta\r");
    editor.line = Arc::new("x".repeat(20 * 1024 * 1024));
    editor.cursor = editor.line.len();
    let (sent, echo) = editor.feed_echo(b"\x15ok\r");
    assert_eq!(sent, b"ok\r");
    let latest = editor.history.back().unwrap().capacity();
    println!("latest_capacity={latest} history_entries={}", editor.history.len());
    assert_eq!(latest, 2);
    assert_eq!(editor.history_bytes, editor.history.iter().map(|line| line.capacity()).sum::<usize>());
    for expected in ["ok", "beta", "alpha"] {
        editor.feed(b"\x1b[A");
        assert_eq!(editor.line.as_str(), expected);
    }
    assert!(echo.segments().any(|segment| segment == b"ok"));
}
