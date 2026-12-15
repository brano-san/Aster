use super::*;

const CTRL: Mods = Mods { ctrl: true, ..Mods::NONE };
const SHIFT: Mods = Mods { shift: true, ..Mods::NONE };

#[test]
fn unicode_selection_and_multiline_paste_are_reversible() {
    let mut editor = TextEditor::new("a界\r\nb");
    editor.place_cursor(0, 1, false);
    editor.key(Key::Right, SHIFT, 4, true);
    assert_eq!(editor.selected_text(), "界");
    editor.insert("x\r\ny");
    assert_eq!(editor.text(), "ax\ny\nb");
    assert_eq!(editor.cursor_position(), (1, 1));
    assert!(editor.key(Key::Char('Z'), CTRL, 4, true));
    assert_eq!(editor.text(), "a界\nb");
    assert_eq!(editor.selected_text(), "界");
    assert!(editor.key(Key::Char('Y'), CTRL, 4, true));
    assert_eq!(editor.text(), "ax\ny\nb");
}

#[test]
fn vertical_motion_restores_the_column_after_a_short_line() {
    let mut editor = TextEditor::new("abcd\nx\nabcd\nlast");
    editor.place_cursor(0, 3, false);
    editor.key(Key::Down, Mods::NONE, 2, true);
    assert_eq!(editor.cursor_position(), (1, 1));
    editor.key(Key::Down, Mods::NONE, 2, true);
    assert_eq!(editor.cursor_position(), (2, 3));
    editor.reveal_cursor(2, 2);
    assert_eq!((editor.top, editor.left), (1, 2));
    editor.scroll(10, 2);
    assert_eq!(editor.top, 2);
}

#[test]
fn readonly_text_allows_navigation_and_selection_without_edits() {
    let mut editor = TextEditor::new("one\ntwo");
    editor.key(Key::Char('A'), CTRL, 4, false);
    assert_eq!(editor.selected_text(), "one\ntwo");
    for key in [Key::Backspace, Key::Delete, Key::Enter, Key::Tab, Key::Char('Z')] {
        assert!(!editor.key(key, CTRL, 4, false));
    }
    assert_eq!(editor.text(), "one\ntwo");
}

#[test]
fn editor_index_tracks_edits_at_breaks_undo_and_final_empty_line() {
    fn verify(e: &TextEditor) {
        let lines: Vec<_> = e.text().split('\n').collect();
        assert_eq!(e.line_count(), lines.len());
        let mut start = 0;
        for (row, line) in lines.iter().enumerate() {
            assert_eq!(e.lines_from(row).next(), Some((start, *line)));
            assert_eq!(e.offset(row, usize::MAX), start + line.len());
            start += line.len() + 1;
        }
        assert!(e.lines_from(lines.len()).next().is_none());
        let prefix = &e.text()[..e.cursor];
        assert_eq!(e.cursor_position(), (prefix.matches('\n').count(), prefix.rsplit('\n').next().unwrap().chars().count()));
    }
    for mut editor in [TextEditor::default(), TextEditor::new("α\r\n\n界\n"), TextEditor::verbatim("a\r\nb\n".into())] {
        verify(&editor);
        editor.place_cursor(1, 0, false);
        editor.insert("界\r\nж\n");
        verify(&editor);
        editor.place_cursor(0, 0, true);
        editor.replace_selection("abc\n");
        verify(&editor);
        for redo in [false, false, true, true] {
            assert!(editor.undo(redo));
            verify(&editor);
        }
    }
    let mut large = TextEditor::new(&"a\n".repeat(100_000));
    large.place_cursor(100_000, 0, false);
    assert_eq!(large.cursor_position(), (100_000, 0));
    assert_eq!(large.lines_from(100_000).next(), Some((200_000, "")));
}

#[test]
fn editor_history_keeps_only_the_changed_utf8_range() {
    let original = "a".repeat(65_536 - 128) + &"\n".repeat(128);
    let mut e = TextEditor::new(&original);
    for i in 1..=128 {
        e.key(Key::Char('A'), CTRL, 1, true);
        assert!(e.replace_selection(&original[..original.len() - i]));
    }
    assert_eq!(e.history_bytes, 128);
    for _ in 0..128 { assert!(e.undo(false)); }
    assert_eq!(e.text(), original);
    assert_eq!(e.selected_text(), original);
    for _ in 0..128 { assert!(e.undo(true)); }
    assert_eq!(e.text(), &original[..original.len() - 128]);
    assert!(e.undo(false));
    e.insert("λ");
    assert!(!e.undo(true));
}

#[test]
fn editor_history_bounds_both_directions_and_swaps_large_replacements() {
    let mut e = TextEditor::new("界 αx界");
    assert!(e.replace(0..e.text.len(), "界 βx界"));
    assert_eq!(e.history_bytes, 2);
    assert!(e.undo(false));
    assert_eq!(e.text(), "界 αx界");
    assert!(e.undo(true));
    for _ in 0..130 { e.insert("a"); }
    assert_eq!(e.undo.len(), HISTORY_LIMIT);
    let huge = "z".repeat(HISTORY_BYTES + 1);
    e.replace(0..e.text.len(), &huge);
    let ptr = e.text.as_ptr();
    e.replace(0..e.text.len(), "b");
    assert_eq!(e.undo.len(), 1);
    assert!(e.undo(false));
    assert_eq!(e.text.as_ptr(), ptr);
    assert!(!e.undo(false));
    assert!(e.undo(true));
    assert_eq!(e.text(), "b");
}

#[test]
fn editor_dense_lines_limit_index_and_prefix_work() {
    let mut measurements = Vec::new();
    for line in ["\n", "x\n", &("x".repeat(79) + "\n")] {
        let count = 8 * 1024 * 1024 / line.len();
        let mut editor = TextEditor::verbatim(line.repeat(count));
        let storage = |e: &TextEditor| e.starts.storage();
        let initial = storage(&editor);
        editor.place_cursor(0, 0, false);
        assert!(editor.insert("z"));
        let edited = storage(&editor);
        assert_eq!(editor.start(count), count * line.len() + 1);
        assert!(editor.undo(false));
        assert_eq!(editor.start(count), count * line.len());
        assert!(editor.undo(true));
        assert_eq!(editor.start(count), count * line.len() + 1);
        assert_eq!(editor.line_count(), count + 1);
        measurements.push((initial, edited, storage(&editor)));
    }
    assert!(measurements.iter().all(|&(a, b, c)| [a,b,c].iter().all(|&(bytes, blocks)| bytes < 2 * 1024 * 1024 && blocks < 4096)), "lines {measurements:?}");
}
