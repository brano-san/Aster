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
    cells.capture(&t, 0, &Palette::DARK, false, |_, _, _| {});
    assert!(cells.ink[0].two);
    assert_eq!(cells.ink[1].col, 2);
    assert_eq!(cells.ink.last().unwrap().col, 3);
    assert_eq!(cells.marks, ['\u{301}']);
    t.feed(b"\x1b[2J");
    assert_eq!(cells.ink[0].c, '界');
    cells.clear();
    cells.capture(&t, 1, &Palette::DARK, true, |_, _, _| {});
    assert_eq!(cells.ink.len(), 12);
    assert!(cells.marks.is_empty());
    cells.clear();
    cells.capture(&t, 2, &Palette::DARK, false, |_, _, _| {});
    assert!(cells.ink.is_empty());
}
