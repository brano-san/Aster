use super::*;
use crate::input::{Event, Key, Mods};
use std::sync::Arc;

#[test]
fn announcements_join_completed_lines_throttle_and_discard_background_output() {
    let profile = crate::profile::Profile::new("local:a", "A", "shell", &[]);
    let mut config = crate::config::Config::default();
    config.accessibility.announce_output = true;
    let mut app = App::new(config, vec![profile.clone()], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let now = app.clock();
    let old = app.focused_terminal().unwrap().clone();
    old.lock().feed("first\r\nвторая\r\n".as_bytes());
    app.update_announcer(now);
    app.update_announcer(now + std::time::Duration::from_millis(499));
    assert!(app.announcer.latest.is_none());
    app.update_announcer(now + std::time::Duration::from_millis(500));
    assert_eq!(app.announcer.latest.as_ref().unwrap().2, "first\nвторая");
    app.open_tab(profile);
    old.lock().feed(b"background\r\n");
    assert!(!old.lock().has_announcement());
    let current = app.focused_terminal().unwrap().clone();
    current.lock().feed(format!("{}\r\n", "界".repeat(550)).as_bytes());
    app.update_announcer(now + std::time::Duration::from_secs(1));
    app.update_announcer(now + std::time::Duration::from_millis(1500));
    assert_eq!(app.announcer.latest.as_ref().unwrap().2.chars().count(), 500);
}

#[test]
fn accessible_document_covers_history_and_maps_offscreen_unicode_to_cells() {
    let mut term = Terminal::new(aster_vt::Size::new(20, 3), Default::default(), Arc::new(|_| {}));
    term.feed("one\r\n界e\u{301}\r\nthree\r\nfour\r\nfive".as_bytes());
    let bounds = Rect::new(0.0, 0.0, 160.0, 48.0);
    let metrics = Metrics { w: 8.0, h: 16.0, baseline: 12.0, px: 12.0 };
    let projection = Projection::new(&term, bounds, metrics, 4..7, None);
    assert_eq!(projection.text.value, "one\n界e\u{301}\nthree\nfour\nfive");
    assert_eq!(projection.positions, [(1, 0), (1, 2)]);
    for index in 5..7 {
        assert_eq!(Projection::new(&term, bounds, metrics, index..index + 1, None).positions, [(1, 2)]);
    }
    assert_eq!(projection.first, -2);
    assert_eq!(projection.text.lines[1].bounds.h, 0.0);
    assert_eq!(projection.text.lines[2].bounds.y, 0.0);
    for _ in 0..10_010 { term.feed(b"\r\nrow"); }
    let recent = Projection::new(&term, bounds, metrics, 0..0, None);
    assert!(recent.text.lines.len() <= 10_000);
    assert!(recent.positions.is_empty());
    assert!(recent.text.value.ends_with("row"));
}

#[test]
fn projected_document_reuses_unchanged_text_and_throttles_only_output() {
    let source = Arc::new(aster_vt::FairMutex::new(Terminal::new(aster_vt::Size::new(12, 3), Default::default(), Arc::new(|_| {}))));
    let now = std::time::Instant::now();
    let mut cache = DocumentCache::default();
    let bounds = Rect::new(0.0, 0.0, 120.0, 48.0);
    let metrics = Metrics { w: 10.0, h: 16.0, px: 12.0, baseline: 12.0 };
    let original = cache.document(&source, bounds, metrics, now);
    source.lock().feed(b"new");
    assert!(Arc::ptr_eq(&original.0, &cache.document(&source, bounds, metrics, now).0));
    let due = cache.due.unwrap();
    let updated = cache.document(&source, bounds, metrics, due);
    assert!(updated.value.starts_with("new"));
    assert!(Arc::ptr_eq(&updated.0, &cache.document(&source, bounds, metrics, due).0));
    source.lock().resize(aster_vt::Size::new(10, 4));
    assert!(!Arc::ptr_eq(&updated.0, &cache.document(&source, bounds, metrics, due).0));
}


#[test]
fn one_announcement_is_delivered_once_across_focus_changes() {
    let mut last = None;
    let mut tree = Tree { focus: Some(5), announcement: Some((4, 5, "ready".into())), ..Default::default() };
    assert_eq!(tree.fresh_announcement(&mut last), Some((5, "ready")));
    tree.focus = None;
    assert_eq!(tree.fresh_announcement(&mut last), None);
    tree.focus = Some(5);
    assert_eq!(tree.fresh_announcement(&mut last), None);
    tree.announcement = Some((5, 5, "again".into()));
    assert_eq!(tree.fresh_announcement(&mut last), Some((5, "again")));
}

#[test]
fn scrolling_reuses_only_unchanged_unselected_history_and_keeps_offsets_visible() {
    let source = Arc::new(aster_vt::FairMutex::new(Terminal::new(aster_vt::Size::new(12, 4), Default::default(), Arc::new(|_| {}))));
    let mut cache = DocumentCache::default();
    let bounds = Rect::new(0.0, 0.0, 120.0, 64.0);
    let metrics = Metrics { w: 10.0, h: 16.0, px: 12.0, baseline: 12.0 };
    source.lock().feed("界e\u{301} 123456789\r\n\r\n".repeat(4000).as_bytes());
    let mut now = std::time::Instant::now();
    for step in [0, 1, 1, 3000, 9000, -1, -5000, -9000, 2, 1] {
        if step == 2 { source.lock().feed(b"updated"); }
        source.lock().scroll(aster_vt::Scroll::Delta(step));
        now += std::time::Duration::from_secs(1);
        let document = cache.document(&source, bounds, metrics, now);
        let exact = Projection::new(&source.lock(), bounds, metrics, 0..0, None);
        assert_eq!(*document, exact.text);
        let snapshot = cache.cached.as_ref().unwrap();
        let vt = source.lock();
        for range in [0..1, 2..13, 101..140, 120..120] {
            let expected = Projection::new(&vt, bounds, metrics, range.clone(), None);
            assert_eq!(snapshot.selection(&vt, range.start, range.end), expected.positions);
        }
        assert!(document.lines.iter().filter(|line| line.bounds.h == 0.0).all(|line| line.offsets.capacity() == 0));
    }
    source.lock().feed(b"\x1b[?1049hnew");
    let new = cache.document(&source, bounds, metrics, now + std::time::Duration::from_secs(1));
    assert!(!new.value.contains('界'));
}

thread_local! { pub(super) static BUFFER_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[test]
fn live_selection_reuses_history_only_while_unselected_and_unchanged() {
    let source = Arc::new(aster_vt::FairMutex::new(Terminal::new(aster_vt::Size::new(12, 4), Default::default(), Arc::new(|_| {}))));
    let mut cache = DocumentCache::default();
    let bounds = Rect::new(0.0, 0.0, 120.0, 64.0);
    let metrics = Metrics { w: 10.0, h: 16.0, px: 12.0, baseline: 12.0 };
    source.lock().feed("界e\u{301} 1234  \r\n\r\n".repeat(80).as_bytes());
    let mut now = std::time::Instant::now();
    for (first, last, scroll, output) in [(1, 2, 0, false), (2, 3, 0, false), (-2, 1, 0, false), (-4, -3, 2, false), (1, 2, -2, true)] {
        let point = |line, col| aster_vt::Point::new(aster_vt::Line(line), aster_vt::Column(col));
        {
            let mut term = source.lock();
            if output { term.feed(b"update\r\n"); }
            term.scroll(if scroll < 0 { aster_vt::Scroll::Bottom } else { aster_vt::Scroll::Delta(scroll) });
            term.start_selection(SelectionType::Simple, point(first, 1), Side::Left);
            term.update_selection(point(last, 9), Side::Right);
        }
        now += std::time::Duration::from_secs(1);
        let document = cache.document(&source, bounds, metrics, now);
        let exact = Projection::new(&source.lock(), bounds, metrics, 0..0, None);
        assert_eq!(*document, exact.text);
        assert_eq!(cache.cached.as_ref().unwrap().history_selected, first < 0);
    }
}

#[test]
fn document_reads_contiguous_uncached_rows_once() {
    let mut term = Terminal::new(aster_vt::Size::new(20, 3), aster_vt::Options { scrollback: 12000, ..Default::default() }, Arc::new(|_| {}));
    term.feed("one\r\n\r\n界e\u{301}\r\n".repeat(4000).as_bytes());
    let bounds = Rect::new(0.0, 0.0, 160.0, 48.0);
    let metrics = Metrics { w: 8.0, h: 16.0, baseline: 12.0, px: 12.0 };
    let mut passes = Vec::new();
    for select in [false, true] {
        if select {
            let at = aster_vt::Point::new(aster_vt::Line(1), aster_vt::Column(0));
            term.start_selection(SelectionType::Simple, at, Side::Left);
            term.update_selection(at, Side::Right);
        }
        BUFFER_PASSES.set(0);
        let projection = Projection::new(&term, bounds, metrics, 0..5, None);
        assert_eq!(projection.text.lines.len(), 10_000);
        assert!(projection.text.value.contains("one\n\n界"));
        passes.push(BUFFER_PASSES.get());
    }
    assert_eq!(passes, [1, 1]);
}

fn surface() -> (App, aster_gfx::text::Gfx<crate::support::Mono>) {
    let (mut app, gfx) = crate::support::first_frame();
    app.on_event(Event::Focus(true));
    app.take_effects();
    (app, gfx)
}

fn focused(app: &mut App) -> Node {
    let tree = app.accessibility_tree();
    tree.node(tree.focus.expect("focus")).expect("focused node").clone()
}

fn named(app: &mut App, name: &str) -> Node {
    app.accessibility_tree().nodes.into_iter().rfind(|node| node.name == name).unwrap_or_else(|| panic!("no node named {name}"))
}

#[test]
fn menu_items_follow_the_keyboard_and_run_the_clicked_command() {
    let (mut app, mut gfx) = surface();
    app.open_terminal_menu(100.0, 100.0);
    app.frame(&mut gfx, false);
    let tree = app.accessibility_tree();
    let geo = app.menu_geometry().unwrap();
    let items: Vec<_> = tree.nodes.iter().filter(|node| node.role == Role::ListItem).collect();
    assert_eq!(items.len(), geo.rows.len());
    for (item, (i, rect)) in items.iter().zip(&geo.rows) {
        let menu = app.menu.as_ref().unwrap();
        assert_eq!((item.name.as_str(), item.invokable, item.bounds), (menu.entries[*i].shown_label(), menu.enabled(*i), *rect));
    }
    let copy = named(&mut app, "Copy");
    assert!(!copy.invokable);
    app.on_event(Event::Accessibility(Action::Invoke(copy.id)));
    assert!(app.menu_open());
    crate::support::press(&mut app, Key::Down, Mods::NONE);
    let item = focused(&mut app);
    assert_eq!((item.role, item.name.as_str(), item.selected), (Role::ListItem, "Paste", true));
    let split = named(&mut app, "Split to the right");
    app.on_event(Event::Accessibility(Action::SelectItem(split.id)));
    assert_eq!(focused(&mut app).id, split.id);
    app.on_event(Event::Accessibility(Action::Invoke(split.id)));
    assert!(!app.menu_open());
    assert_eq!(app.tabs[0].root.panes().len(), 2);
}

#[test]
fn the_close_question_is_answered_through_its_buttons() {
    for (label, closed) in [("Cancel", false), ("Close", true)] {
        let (mut app, _) = surface();
        let pane = app.focused_pane().unwrap();
        app.confirm_programs(crate::close::CloseTarget::Pane(pane), vec!["job".into()]);
        crate::support::settle(&mut app);
        let first = focused(&mut app);
        assert_eq!((first.name.as_str(), first.selected), ("Close", true));
        let cancel = named(&mut app, "Cancel");
        app.on_event(Event::Accessibility(Action::Focus(cancel.id)));
        assert_eq!(focused(&mut app).id, cancel.id);
        let button = named(&mut app, label);
        app.on_event(Event::Accessibility(Action::Invoke(button.id)));
        assert!(app.close_confirm().is_none());
        assert_eq!(app.panes.contains_key(&pane), !closed);
    }
}

#[test]
fn a_prompt_that_just_appeared_ignores_accessible_actions() {
    let (mut app, _) = surface();
    let pane = app.focused_pane().unwrap();
    app.ask_paste_for("one\ntwo".into(), crate::paste::PasteReason::Multiline, vec![pane], false);
    let paste = named(&mut app, "Paste");
    app.on_event(Event::Accessibility(Action::Invoke(paste.id)));
    assert!(app.paste_confirm().is_some());
    crate::support::settle(&mut app);
    app.on_event(Event::Accessibility(Action::Invoke(paste.id)));
    assert!(app.paste_confirm().is_none());
    assert!(app.take_effects().iter().any(|effect| matches!(effect, crate::app::Effect::Write { .. })));
}

#[test]
fn renaming_reports_the_field_with_its_caret_and_selection() {
    for (command, name) in [(crate::keymap::Action::RenameTab, "Rename tab"), (crate::keymap::Action::RenamePane, "Rename pane")] {
        let (mut app, mut gfx) = surface();
        app.set_primary_selection_enabled(true);
        app.run(command);
        crate::support::press(&mut app, Key::Backspace, Mods { ctrl: true, ..Mods::NONE });
        crate::support::typed(&mut app, "días");
        app.frame(&mut gfx, false);
        let field = focused(&mut app);
        assert_eq!((field.role, field.name.as_str()), (Role::Edit, name));
        let text = field.text.unwrap();
        assert_eq!((text.value.as_str(), text.caret, text.selection), ("días", Some(4), None));
        crate::support::press(&mut app, Key::Left, Mods { shift: true, ..Mods::NONE });
        crate::support::press(&mut app, Key::Left, Mods { shift: true, ..Mods::NONE });
        let text = focused(&mut app).text.unwrap();
        assert_eq!((text.caret, text.selection), (Some(2), Some((2, 4))));
    }
}
