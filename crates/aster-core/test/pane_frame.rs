use super::*;

#[test]
fn capture_keeps_combining_marks_masked_spaces_and_wide_cells() {
    let mut app = crate::app::App::new(Default::default(), vec![crate::profile::Profile::new("local:a", "A", "shell", &[])], true, None, std::sync::Arc::new(|| {}));
    app.open_default_tab();
    let terminal = app.focused_terminal().unwrap();
    let mut t = terminal.lock();
    t.resize(aster_vt::Size::new(12, 3));
    t.feed("界e\u{301}\x1b[4m \x1b[0m".as_bytes());
    let mut cells = Cells::default();
    cells.capture(&t, 0, None, &Palette::DARK, false, |_, _, _| {});
    assert!(cells.ink[0].two);
    assert_eq!(cells.ink[1].col, 2);
    assert!(!cells.ink[0].has_marks);
    assert!(cells.ink[1].has_marks);
    assert_eq!(cells.mark_ends, [1]);
    assert_eq!(cells.ink.last().unwrap().col, 3);
    assert_eq!(cells.marks, ['\u{301}']);
    t.feed(b"\x1b[2J");
    assert_eq!(cells.ink[0].c, '界');
    cells.clear();
    cells.capture(&t, 1, None, &Palette::DARK, true, |_, _, _| {});
    assert_eq!(cells.ink.len(), 12);
    assert!(cells.marks.is_empty());
    assert!(cells.mark_ends.is_empty());
    cells.clear();
    cells.capture(&t, 2, None, &Palette::DARK, false, |_, _, _| {});
    assert!(cells.ink.is_empty());
}

#[test]
fn shared_storage_holds_the_largest_active_pane_across_frames() {
    let vt = Terminal::new(aster_vt::Size::new(100, 80), Default::default(), std::sync::Arc::new(|_| {}));
    let mut cells = Cells::default();
    let mut instances = Vec::new();
    for _ in 0..40 {
        for rows in [80, 1] {
            for line in 0..rows {
                cells.capture(&vt, line, None, &Palette::DARK, true, |_, _, _| {});
            }
            assert_eq!(cells.ink.len(), 100 * rows);
            cells.finish_pane(1, false, &mut instances);
            assert!(cells.ink.is_empty());
        }
        cells.finish_frame(false);
        assert!(cells.ink.capacity() >= 8000);
    }
}

#[test]
#[cfg(target_pointer_width = "64")]
fn captured_ink_size_on_64_bit_targets() {
    assert_eq!(std::mem::size_of::<Ink>(), 32);
}

#[test]
fn repeated_screen_has_one_owner_and_a_bounded_reserve() {
    let vt = Terminal::new(aster_vt::Size::new(100, 4), Default::default(), std::sync::Arc::new(|_| {}));
    let mut cells = Cells::default();
    for (pane, eligible, reused) in [(1, true, false), (1, true, true), (2, true, false), (2, false, false), (2, true, false)] {
        cells.select(Some(pane));
        cells.capture(&vt, 0, None, &Palette::DARK, true, |_, _, _| {});
        assert_eq!(eligible && cells.same_row(pane, 0..100, 0), reused);
        cells.finish_pane(pane, eligible, &mut Vec::new());
    }
    cells.ink.reserve(16_385);
    cells.finish_pane(2, true, &mut Vec::new());
    assert!(!cells.previous_valid);
}
