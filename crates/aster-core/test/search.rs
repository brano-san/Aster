use crate::app::{App, Effect};
use crate::config::Config;
use crate::input::{Event, Key, Mods, MouseButton};
use aster_gfx::text::Gfx;
use std::sync::Arc;

use crate::support::Mono;

const CTRL_SHIFT: Mods = Mods { ctrl: true, shift: true, alt: false, meta: false };

fn ready() -> (App, Gfx<Mono>) {
    let (mut a, g) = crate::support::first_frame();
    a.take_effects();
    a.focused_terminal().unwrap().lock().feed(b"error: one\r\nok\r\nerror: two\r\n");
    (a, g)
}

fn take_request(a: &mut App) -> crate::search::Request {
    a.request_pane_search(a.clock() + std::time::Duration::from_secs(1));
    a.take_effects().into_iter().find_map(|e| if let Effect::SearchPane(request) = e { Some(request) } else { None }).unwrap()
}

fn run_search(a: &mut App) {
    take_request(a).run(|id, update| a.pane_search_update(id, update));
}

#[test]
fn a_new_query_cancels_the_queued_request_and_discards_late_replies() {
    let (mut a, _) = ready();
    a.open_search();
    a.search_paste("error");
    let stale = take_request(&mut a);
    a.search_paste(": one");
    stale.run(|_, _| panic!("cancelled search reported a result"));
    run_search(&mut a);
    let bar = a.search.as_ref().unwrap();
    assert_eq!(bar.count, 1);
    assert!(!bar.pending);
}

#[test]
fn typing_in_the_search_bar_finds_text_without_reaching_the_shell() {
    let (mut a, mut g) = ready();
    a.on_event(Event::Key { key: Key::Char('F'), mods: CTRL_SHIFT, pressed: true });
    a.on_event(Event::Char('\u{6}'));
    for c in "error".chars() {
        a.on_event(Event::Char(c));
    }
    run_search(&mut a);
    a.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
    a.on_event(Event::Char('\r'));
    assert!(a.take_effects().iter().all(|e| !matches!(e, Effect::Write { .. })), "keys typed into search never reach the pty");
    let bar = a.search.clone().unwrap();
    assert_eq!(bar.query, "error");
    assert!(!bar.missing && !bar.error);
    a.frame(&mut g, false);
    a.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
    assert!(a.search.is_none());
}

#[test]
fn toggles_persist_in_the_config_and_bad_regexes_are_flagged() {
    let (mut a, mut g) = ready();
    a.open_search();
    a.frame(&mut g, false);
    let geo = a.search_geometry().unwrap();
    let regex = geo.buttons.iter().find(|(h, _)| *h == crate::search::SearchHit::Regex).unwrap().1;
    a.on_event(Event::MouseDown { x: regex.x + 2.0, y: regex.y + 2.0, button: MouseButton::Left, clicks: 1 });
    assert!(a.config().terminal.search_options.regex);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SaveConfig(t) if t.contains("regex = true"))));
    a.on_event(Event::Char('('));
    run_search(&mut a);
    assert!(a.search.as_ref().unwrap().error);
    a.on_event(Event::Key { key: Key::Backspace, mods: Mods::NONE, pressed: true });
    for c in "nothing here".chars() {
        a.on_event(Event::Char(c));
    }
    run_search(&mut a);
    assert!(a.search.as_ref().unwrap().missing);
}

#[test]
fn dense_matches_draw_marks_along_the_right_edge() {
    let (mut a, mut g) = ready();
    a.open_search();
    for c in "needle".chars() {
        a.on_event(Event::Char(c));
    }
    let mut text = String::new();
    for i in 0..3000 {
        text.push_str(&format!("needle {i}\r\n"));
    }
    a.focused_terminal().unwrap().lock().feed(text.as_bytes());
    run_search(&mut a);
    a.frame(&mut g, false);
    let pane = a.layout.panes[0].1;
    let edge = g.dl.instances.iter().filter(|i| i.rect[0] >= pane.x + pane.w - 7.0 && i.rect[2] <= 7.0 && i.rect[3] <= 5.0).count();
    assert!(edge > 50, "marks drawn: {edge}, count {}", a.search.as_ref().unwrap().count);
}

#[test]
fn ruler_maps_rows_and_merges_adjacent_marks_in_favor_of_current() {
    use crate::search::{ruler_marks, ruler_row, ruler_track, ruler_viewport};
    use aster_gfx::render::Rect;
    let pane = Rect::new(20.0, 50.0, 180.0, 100.0);
    let track = ruler_track(pane, 1.5);
    assert_eq!(track, Rect::new(191.0, 50.0, 9.0, 100.0));
    assert_eq!(ruler_row(track, 50.0, 200), Some(0));
    assert_eq!(ruler_row(track, 100.0, 200), Some(100));
    assert_eq!(ruler_row(track, 149.99, 200), Some(199));
    assert_eq!(ruler_row(track, 150.0, 200), None);
    assert_eq!(ruler_row(track, 100.0, 0), None);
    let marks = ruler_marks(track, &[0, 80, 81, 115, 199], Some(81), 200);
    assert_eq!(marks.len(), 4);
    assert_eq!(marks.iter().filter(|mark| mark.current).count(), 1);
    assert_eq!(marks[1].rect.y, 90.0);
    assert!(marks.iter().all(|mark| mark.rect.h == 2.0 && mark.rect.y >= track.y && mark.rect.bottom() <= track.bottom()));
    assert_eq!(ruler_viewport(track, 50, 100, 200), Rect::new(191.0, 75.0, 9.0, 50.0));
    let small = ruler_viewport(track, 99_960, 40, 100_000);
    assert_eq!(small.bottom(), track.bottom());
    assert!(small.h >= 2.0);
}

#[test]
fn ruler_click_centers_the_clicked_row_and_selects_the_nearest_match() {
    let (mut app, mut gfx) = ready();
    let term = app.focused_terminal().unwrap().clone();
    term.lock().feed("\r\n".repeat(150).as_bytes());
    app.open_search();
    app.search_paste("error");
    run_search(&mut app);
    app.frame(&mut gfx, false);
    let track = app.search_ruler_rect().unwrap();
    let before = term.lock().search_overview().unwrap();
    let row = before.total_lines / 2;
    let y = track.y + (row as f32 + 0.5) / before.total_lines as f32 * track.h;
    app.on_event(Event::MouseDown { x: track.x + 1.0, y, button: MouseButton::Left, clicks: 1 });
    let after = term.lock().search_overview().unwrap();
    assert_eq!(after.viewport_start + after.viewport_rows / 2, row);
    assert_eq!(after.current_row, after.rows.last().copied());
    assert!(app.take_effects().iter().all(|e| !matches!(e, Effect::Write { .. })));
    app.close_search();
    assert!(app.search_ruler_rect().is_none());
}

#[test]
fn unicode_word_deletion_in_search() {
    let (mut a, _) = ready();
    a.open_search();
    a.search_paste("а б");
    a.search_key(Key::Backspace, Mods { ctrl: true, ..Mods::NONE });
    assert_eq!(a.search.as_ref().unwrap().query, "а ");
}

#[test]
fn sticky_header_never_obscures_plain_or_regex_search_navigation() {
    for regex in [false, true] {
        let (mut a, _) = ready();
        a.config.terminal.sticky_command = true;
        a.config.terminal.search_options.regex = regex;
        let term = a.focused_terminal().unwrap().clone();
        {
            let mut vt = term.lock();
            vt.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07produce\r\n\x1b]133;C\x07");
            vt.feed("before\r\n".repeat(75).as_bytes());
            vt.feed(b"needle42\r\n");
            vt.feed("after\r\n".repeat(250).as_bytes());
        }
        a.open_search();
        a.search_paste(if regex { "needle[0-9]+" } else { "needle42" });
        run_search(&mut a);
        for step in [false, true] {
            if step {
                term.lock().scroll(aster_vt::Scroll::Bottom);
                a.search_step(true);
            }
            let mut vt = term.lock();
            assert!(vt.visible_command_blocks().iter().any(|block| block.sticky.is_some()));
            assert!(vt.visible_matches().iter().any(|hit| hit.current && hit.line == 1));
        }
    }
}

#[test]
fn command_jump_reserves_a_row_only_when_the_header_is_enabled() {
    let (mut a, _) = ready();
    let id = a.focused_pane().unwrap();
    let term = a.focused_terminal().unwrap().clone();
    let command = {
        let mut vt = term.lock();
        vt.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07produce\r\n\x1b]133;C\x07");
        vt.feed("output\r\n".repeat(200).as_bytes());
        vt.feed(b"\x1b]133;D;0\x07");
        vt.command_history()[0].id
    };
    for sticky in [false, true] {
        a.config.terminal.sticky_command = sticky;
        a.search_command_output(id, &command.to_string());
        a.close_overlay();
        let vt = term.lock();
        let start = vt.command_bounds(command).unwrap().0;
        assert_eq!(vt.display_offset() as i32 + start.line.0, i32::from(sticky));
    }
}

#[test]
fn archive_selection_survives_frames_but_late_replies_cannot_override_live_navigation() {
    let (mut a, mut g) = ready();
    let id = a.focused_pane().unwrap();
    {
        let term = a.focused_terminal().unwrap();
        let mut vt = term.lock();
        vt.set_options(aster_vt::Options { scrollback: 5, ..Default::default() });
        vt.archive_limit(1);
        vt.feed(b"needle old\r\n");
        vt.feed("other\r\n".repeat(200).as_bytes());
        vt.feed(b"needle new");
    }
    a.open_search();
    a.search_paste("needle");
    run_search(&mut a);
    assert_eq!(a.pane_search.archived, 1);
    a.search_step(true);
    let (request, line) = a.take_effects().into_iter().find_map(|e| match e {
        Effect::ReadArchive { request, line, .. } => Some((request, line)),
        _ => None,
    }).unwrap();
    a.frame(&mut g, false);
    assert_eq!(a.search.as_ref().unwrap().current, Some(1));
    a.search_step(false);
    a.archive_line(id, request, line, Ok("stale".into()));
    assert_eq!(a.tabs.len(), 1);
    assert!(a.search.is_some());
}

#[test]
fn search_in_retained_output_ends_only_on_session_replacement() {
    let (mut a, _) = ready();
    let id = a.focused_pane().unwrap();
    a.panes.get_mut(&id).unwrap().profile.hold = true;
    a.open_search();
    a.search_paste("error");
    run_search(&mut a);
    a.exited(id, Some(0));
    assert_eq!(a.search.as_ref().unwrap().query, "error");
    a.restart_session(id);
    assert!(a.search.is_none());
}

#[test]
fn archive_read_failure_advances_in_both_directions_and_ignores_late_results() {
    for older in [true, false] {
        let (mut a, _) = ready();
        let id = a.focused_pane().unwrap();
        {
            let term = a.focused_terminal().unwrap();
            let mut vt = term.lock();
            vt.set_options(aster_vt::Options { scrollback: 5, ..Default::default() });
            vt.archive_limit(1);
            vt.feed(&b"needle\r\n".repeat(3));
            vt.feed(&b"other\r\n".repeat(200));
        }
        a.open_search();
        a.search_paste("needle");
        run_search(&mut a);
        assert_eq!(a.pane_search.archived, 3);
        let step = |a: &mut App| {
            a.search_step(older);
            a.take_effects().into_iter().find_map(|e| match e {
                Effect::ReadArchive { request, line, .. } => Some((request, line)),
                _ => None,
            }).unwrap()
        };
        let (first, edge) = step(&mut a);
        a.archive_line(id, first, edge, Err(std::io::Error::other("read failed")));
        let (next, line) = step(&mut a);
        assert_eq!(line, if older { edge - 1 } else { edge + 1 });
        a.archive_line(id, first, edge, Ok("stale".into()));
        assert!(a.search.is_some());
        a.archive_line(id, next, line, Ok("needle".into()));
        assert!(a.search.is_none());
    }
}

fn archived_search() -> (App, Gfx<Mono>) {
    let (mut a, g) = ready();
    {
        let terminal = a.focused_terminal().unwrap();
        let mut vt = terminal.lock();
        vt.set_options(aster_vt::Options { scrollback: 5, ..Default::default() });
        vt.archive_limit(1);
        vt.feed(b"needle old\r\n");
        vt.feed(&b"other\r\n".repeat(200));
    }
    a.open_search();
    a.search_paste("needle");
    (a, g)
}

#[test]
fn cleared_history_disarms_archive_before_navigation_and_drawing() {
    for draw in [false, true] {
        let (mut a, mut g) = archived_search();
        run_search(&mut a);
        assert_eq!(a.pane_search.archived, 1);
        let snapshot = Arc::downgrade(&a.pane_search.hits.lock().unwrap().snapshot);
        a.focused_terminal().unwrap().lock().feed(b"\x1b[3J");
        if draw { a.frame(&mut g, false); } else { a.search_step(true); }
        assert_eq!(a.search.as_ref().unwrap().count, 0);
        assert!(a.search.as_ref().unwrap().pending);
        assert!(snapshot.upgrade().is_none());
        assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::ReadArchive { .. })));
    }
}

#[test]
fn cleared_history_rejects_delayed_search_completion_and_archive_read() {
    for reveal in [false, true] {
        let (mut a, _) = archived_search();
        let pane = a.focused_pane().unwrap();
        let mut updates = Vec::new();
        take_request(&mut a).run(|id, u| updates.push((id, u)));
        let (id, done) = updates.pop().unwrap();
        assert_eq!(done, aster_vt::search_index::Update::Complete);
        if reveal {
            a.pane_search_update(id, done);
            a.search_step(true);
        }
        let request = a.pane_search.reveal;
        a.focused_terminal().unwrap().lock().feed(b"\x1b[3J");
        if reveal { a.archive_line(pane, request, 0, Ok("stale".into())); } else { a.pane_search_update(id, done); }
        assert_eq!(a.tabs.len(), 1);
        assert_eq!(a.pane_search.archived, 0);
        assert!(a.search.as_ref().unwrap().pending);
        run_search(&mut a);
        assert!(a.search.as_ref().unwrap().missing);
    }
}

#[test]
fn reversing_out_of_the_archive_selects_the_nearest_live_hit() {
    for older in [true, false] {
        let (mut a, _) = archived_search();
        let vt = a.focused_terminal().unwrap();
        vt.lock().feed(b"needle A needle B");
        run_search(&mut a);
        assert_eq!(vt.lock().search_status().unwrap().current, Some(2));
        if older { a.search_step(true); }
        a.search_step(older);
        let request = a.pane_search.reveal;
        assert_ne!(request, 0);
        a.search_step(!older);
        a.archive_line(a.focused_pane().unwrap(), request, 0, Ok("stale".into()));
        let rank = if older { 1 } else { 2 };
        assert_eq!(vt.lock().search_status().unwrap().current, Some(rank));
        assert_eq!(a.search.as_ref().unwrap().current, Some(rank + 1));
        assert_eq!(a.tabs.len(), 1);
    }
}

#[test]
fn moving_a_searched_pane_clears_the_index_and_rejects_late_updates() {
    for pause in [false, true] {
        let (mut a, _) = ready();
        let mut dest = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
        let id = a.focused_pane().unwrap();
        let terminal = a.focused_terminal().unwrap();
        a.open_search();
        a.search_paste("error");
        let mut moved = false;
        take_request(&mut a).run(|job, update| {
            a.pane_search_update(job, update);
            if !moved && pause == (update == aster_vt::search_index::Update::Visible) {
                assert!(a.move_live_pane(id, &mut dest));
                moved = true;
                a.pane_search_update(job, aster_vt::search_index::Update::Complete);
            }
        });
        assert!(moved);
        assert!(a.search.is_none() && dest.search.is_none());
        assert!(terminal.lock().search_status().is_none());
    }
}

#[test]
fn resizing_a_completed_search_defers_one_rebuild_of_a_hundred_thousand_rows() {
    let (mut a, mut gfx) = ready();
    a.set_viewport(210, 180, 1.0);
    a.frame(&mut gfx, false);
    let terminal = a.focused_terminal().unwrap();
    {
        let mut t = terminal.lock();
        t.set_options(aster_vt::Options { scrollback: 100_000, ..Default::default() });
        t.feed(&b"hit\r\n".repeat(100_000));
    }
    a.open_search();
    a.search_paste("hit");
    run_search(&mut a);
    assert_eq!(a.search.as_ref().unwrap().count, 100_000);
    a.set_viewport(250, 180, 1.0);
    a.frame(&mut gfx, false);
    assert_eq!(a.search.as_ref().unwrap().count, 0);
    assert!(terminal.lock().search_status().is_none());
    assert!(a.search.as_ref().unwrap().pending);
    a.set_viewport(280, 180, 1.0);
    a.frame(&mut gfx, false);
    let request = take_request(&mut a);
    a.request_pane_search(a.clock() + std::time::Duration::from_secs(2));
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::SearchPane(_))));
    request.run(|id, u| a.pane_search_update(id, u));
    assert_eq!(a.search.as_ref().unwrap().count, 100_000);
}

#[test]
fn frame_matches_reuse_storage_and_keep_the_current_cell_separate() {
    let (mut a, mut gfx) = ready();
    a.focused_terminal().unwrap().lock().feed(b"xxxxxxxxxx");
    a.open_search();
    a.search_paste("x");
    run_search(&mut a);
    a.frame(&mut gfx, false);
    let matches = &a.pane_search.matches;
    assert!(matches.len() <= 3);
    assert_eq!(matches.iter().filter(|m| m.current).count(), 1);
    assert_eq!(matches.iter().map(|m| m.end - m.start).sum::<usize>(), 10);
    let ptr = matches.as_ptr();
    let marks = a.pane_search.projection.marks.as_ptr();
    a.frame(&mut gfx, false);
    assert_eq!(a.pane_search.matches.as_ptr(), ptr);
    assert_eq!(a.pane_search.projection.marks.as_ptr(), marks);
    a.close_search();
    assert!(a.pane_search.ruler.is_none());
    assert!(a.pane_search.matches.is_empty());
}

#[test]
fn ruler_projection_tracks_version_selection_geometry_and_total() {
    let mut projection = crate::search::Projection::default();
    let mut index = aster_vt::search::Ruler { version: 1, rows: vec![1, 3].into() };
    let mut track = aster_gfx::render::Rect::new(1.0, 0.0, 4.0, 100.0);
    for (version, current, total, height) in [(1, None, 7, 100.0), (1, Some(1), 7, 100.0), (1, Some(1), 8, 100.0), (1, Some(1), 8, 50.0), (2, None, 8, 50.0)] {
        track.h = height;
        index.version = version;
        if version == 2 { index.rows = vec![2].into(); }
        assert_eq!(projection.update(track, &index, current, total), crate::search::ruler_marks(track, &index.rows, current, total));
    }
}

#[test]
fn growing_wrapped_search_defers_once_before_navigation_and_drawing() {
    for step in [false, true] {
        let (mut a, mut gfx) = ready();
        let terminal = a.focused_terminal().unwrap();
        a.config.terminal.search_options.regex = true;
        a.open_search();
        a.search_paste("x+y");
        terminal.lock().feed(&vec![b'x'; 80_000]);
        run_search(&mut a);
        terminal.lock().feed(b"y");
        assert!(terminal.lock().search_status_bounded().is_err());
        if step { a.search_step(false); } else { a.frame(&mut gfx, false); }
        assert!(a.search.as_ref().unwrap().pending);
        let due = a.pane_search.due.unwrap();
        a.frame(&mut gfx, false);
        assert_eq!(a.pane_search.due, Some(due));
        assert!(terminal.lock().search_status_bounded().unwrap().is_none());
        run_search(&mut a);
        assert_eq!(a.search.as_ref().unwrap().count, 1);
    }
}

#[test]
fn opening_search_ignores_line_breaks_but_preserves_wrapped_selection() {
    let (mut a, _) = ready();
    let term = a.focused_terminal().unwrap();
    term.lock().select_all();
    a.open_search();
    assert!(a.search.as_ref().unwrap().query.is_empty());
    a.close_search();
    {
        let mut vt = term.lock();
        vt.resize(aster_vt::Size::new(8, 3));
        vt.feed(b"\x1b[2J\x1b[Habcdefghijkl");
        let (first, last) = (vt.viewport_point(0, 0), vt.viewport_point(1, 3));
        vt.start_selection(aster_vt::SelectionType::Simple, first, aster_vt::Side::Left);
        vt.update_selection(last, aster_vt::Side::Right);
    }
    a.open_search();
    assert_eq!(a.search.as_ref().unwrap().query, "abcdefghijkl");
}

#[test]
fn over_budget_search_replays_navigation_once() {
    for older in [true, false] {
        let (mut a, _) = ready();
        let term = a.focused_terminal().unwrap();
        term.lock().feed(b"hit\r\nhit\r\nhit\r\n");
        a.config.terminal.search_options.regex = true;
        a.open_search();
        a.search_paste("h.t");
        run_search(&mut a);
        assert_eq!(a.search.as_ref().unwrap().current, Some(3));
        term.lock().feed(&[b'x'; 80000]);
        a.search_step(older);
        assert!(a.search.as_ref().unwrap().pending);
        run_search(&mut a);
        assert_eq!(a.search.as_ref().unwrap().current, Some(if older { 2 } else { 1 }));
    }
}

#[test]
fn over_budget_ruler_replays_click_and_cancels_on_query_change() {
    let (mut a, mut gfx) = ready();
    let term = a.focused_terminal().unwrap();
    term.lock().feed(b"hit\r\nhit\r\nhit\r\n");
    a.config.terminal.search_options.regex = true;
    a.open_search();
    a.search_paste("h.t");
    run_search(&mut a);
    a.frame(&mut gfx, false);
    let track = a.search_ruler_rect().unwrap();
    term.lock().feed(&[b'x'; 80000]);
    assert!(a.search_ruler_click(track.x + 1.0, track.y));
    run_search(&mut a);
    assert_eq!(a.search.as_ref().unwrap().current, Some(1));
    term.lock().feed(&[b'x'; 80000]);
    a.search_step(true);
    a.search_paste("q");
    run_search(&mut a);
    assert!(a.pane_search.deferred.is_none());
    assert_eq!(a.search.as_ref().unwrap().current, None);
}

#[test]
fn over_budget_step_preserves_navigation_before_the_next_frame() {
    let (mut a, _) = ready();
    let term = a.focused_terminal().unwrap();
    term.lock().feed(b"hit\r\nhit\r\nhit\r\n");
    a.config.terminal.search_options.regex = true;
    a.open_search();
    a.search_paste("h.t");
    run_search(&mut a);
    a.search_step(true);
    assert_eq!(a.search.as_ref().unwrap().current, Some(2));
    term.lock().feed(&[b'x'; 80000]);
    a.search_step(true);
    run_search(&mut a);
    assert_eq!(a.search.as_ref().unwrap().current, Some(1));
}

#[test]
fn standard_search_joins_wrapped_repeats_and_keeps_nullable_matches() {
    let (mut a, _) = ready();
    let term = a.focused_terminal().unwrap();
    {
        let mut vt = term.lock();
        vt.resize(aster_vt::Size::new(79, 10));
        vt.feed(b"x");
        vt.feed(&b"abc".repeat(9000));
        vt.feed(b"\r\nabcabc\r\n");
    }
    a.config.terminal.search_options.regex = true;
    for query in ["(?:abc)+", "(?:abc)*", "(?:abc|xyz)*", "x(?:abc)+"] {
        a.open_search();
        a.paste(query.into());
        let mut events = Vec::new();
        take_request(&mut a).run(|id, update| {
            events.push(update);
            a.pane_search_update(id, update);
        });
        assert_eq!(events.first(), Some(&aster_vt::search_index::Update::Visible));
        assert_eq!(events.last(), Some(&aster_vt::search_index::Update::Complete));
        assert_eq!(a.search.as_ref().unwrap().count, if query.starts_with('x') { 1 } else { 2 }, "{query}");
        a.close_search();
    }
}

#[test]
fn pane_search_cancels_after_visible_before_history_and_validates_replacement() {
    let (mut a, _) = ready();
    a.focused_terminal().unwrap().lock().feed(&b"ab".repeat(24_000));
    a.config.terminal.search_options.regex = true;
    a.open_search();
    a.paste("[ab]".into());
    let mut calls = 0;
    take_request(&mut a).run(|_, update| {
        assert_eq!(update, aster_vt::search_index::Update::Visible);
        calls += 1;
        a.paste("(".into());
    });
    assert_eq!(calls, 1);
    run_search(&mut a);
    assert!(a.search.as_ref().unwrap().error);
}

#[test]
fn search_selection_distinguishes_wrapped_scrolled_and_block_rows() {
    use aster_vt::{Scroll, SelectionType, Side, Size};
    let (mut a, _) = ready();
    let term = a.focused_terminal().unwrap();
    {
        let mut vt = term.lock();
        vt.resize(Size::new(8, 3));
        vt.feed(b"\x1b[2J\x1b[Habcdefghijklmnopqrstuvwx\r\nend");
        vt.scroll(Scroll::Delta(1));
    }
    for kind in [SelectionType::Simple, SelectionType::Block, SelectionType::Lines] {
        let mut vt = term.lock();
        let (first, last) = (vt.viewport_point(0, 0), vt.viewport_point(2, 7));
        vt.start_selection(kind, first, Side::Left);
        vt.update_selection(last, Side::Right);
        drop(vt);
        a.open_search();
        assert_eq!(a.search.as_ref().unwrap().query, if kind == SelectionType::Simple { "abcdefghijklmnopqrstuvwx" } else { "" });
        a.close_search();
    }
    term.lock().scroll(Scroll::Bottom);
    term.lock().select_all();
    a.open_search();
    assert!(a.search.as_ref().unwrap().query.is_empty());
}

#[test]
fn an_invalid_expression_is_labelled_where_the_counter_goes() {
    let (mut a, mut g) = ready();
    a.open_search();
    a.search_paste("(ab");
    a.frame(&mut g, false);
    let field = a.search_geometry().unwrap().field;
    let red = Some(aster_gfx::render::Color::rgb(0xD9534F).0);
    let marks = |g: &Gfx<Mono>| g.dl.instances.iter().filter(|i| i.kind == aster_gfx::render::kind::GLYPH && Some(i.color) == red
        && i.rect[0] >= field.x && i.rect[0] < field.right() && i.rect[1] < field.bottom()).count();
    assert_eq!(marks(&g), 0);
    let bar = a.search.as_mut().unwrap();
    bar.pending = false;
    bar.error = true;
    a.frame(&mut g, false);
    assert_eq!(marks(&g), 5);
}

#[test]
fn pointing_at_an_invalid_expression_shows_the_full_reason() {
    let (mut a, mut g) = ready();
    a.open_search();
    a.search_paste("(ab");
    let bar = a.search.as_mut().unwrap();
    bar.pending = false;
    bar.error = true;
    let geo = a.search_geometry().unwrap();
    let below = |a: &mut App, g: &mut Gfx<Mono>| {
        a.frame(g, false);
        g.dl.instances.iter().filter(|i| i.kind == aster_gfx::render::kind::GLYPH && i.color == a.theme.text.0
            && i.rect[1] >= geo.frame.bottom() && i.rect[1] < geo.frame.bottom() + 40.0 && i.rect[0] >= geo.frame.x).count()
    };
    let before = below(&mut a, &mut g);
    a.dirty = false;
    a.on_event(Event::MouseMove { x: geo.field.x + 4.0, y: geo.field.y + 4.0 });
    assert!(a.dirty);
    let reason = "Invalid regular expression".chars().filter(|c| *c != ' ').count();
    assert!(below(&mut a, &mut g) >= before + reason);
    a.dirty = false;
    a.on_event(Event::MouseMove { x: geo.field.x + 9.0, y: geo.field.y + 4.0 });
    assert!(!a.dirty);
    a.on_event(Event::MouseMove { x: geo.frame.x + 9.0, y: geo.frame.bottom() + 200.0 });
    assert_eq!(below(&mut a, &mut g), before);
}
