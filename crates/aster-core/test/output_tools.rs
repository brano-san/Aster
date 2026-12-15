use crate::app::{App, Effect};
use crate::config::Config;
use crate::input::{Event, Key, Mods};
use crate::keymap::Action;
use crate::profile::Profile;
use std::sync::Arc;
use std::time::Duration;

fn app() -> App {
    let mut app = App::new(Config::default(), vec![Profile::new("local:test", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    app.take_effects();
    app
}

#[test]
fn quick_select_copies_a_visible_object_without_sending_input() {
    let mut app = app();
    app.focused_terminal().unwrap().lock().feed(b"https://example.test\r\n");
    app.run(Action::from_id("quick-select").unwrap());
    app.on_event(Event::Char('a'));
    let effects = app.take_effects();
    assert!(effects.iter().any(|e| matches!(e, Effect::SetClipboard(text) if text == "https://example.test")));
    assert!(effects.iter().any(|e| matches!(e, Effect::SetPrimarySelection(text) if text == "https://example.test")));
    assert!(!effects.iter().any(|e| matches!(e, Effect::Write { .. })));
}

#[test]
fn session_search_is_available_alongside_panel_search() {
    assert!(Action::from_id("search-sessions").is_some());
    assert!(Action::from_id("search").is_some());
}

#[test]
fn command_history_action_lists_more_than_the_latest_completed_command() {
    let mut app = app();
    let terminal = app.focused_terminal().unwrap();
    terminal.lock().feed(b"\x1b]133;A\x07$ \x1b]133;B\x07first\r\n\x1b]133;C\x07old output\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07second\r\n\x1b]133;C\x07new output\r\n\x1b]133;D;7\x07");
    app.run(Action::from_id("command-history").expect("the command palette exposes command history"));
    let overlay = app.overlay.as_ref().unwrap();
    let labels: Vec<_> = overlay.items.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(labels, ["second", "first"]);
}

fn command_history_app() -> App {
    let mut app = app();
    let terminal = app.focused_terminal().unwrap();
    terminal.lock().feed(b"\x1b]133;A\x07$ \x1b]133;B\x07first\r\nleft needle \x1b]133;C\x07inside needle one\x1b]133;D;0\x07 right needle\r\n\x1b]133;A\x07$ \x1b]133;B\x07second\r\n\x1b]133;C\x07newer needle\r\n\x1b]133;D;7\x07");
    app.run(Action::CommandHistory);
    app.overlay.as_mut().unwrap().select(1);
    app
}

fn enter(app: &mut App) {
    app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
    app.on_event(Event::Char('\r'));
}

fn ctrl_c(app: &mut App) {
    let mods = Mods { ctrl: true, ..Mods::NONE };
    app.on_event(Event::Key { key: Key::Char('C'), mods, pressed: true });
    app.on_event(Event::Char('\u{3}'));
}

#[test]
fn copy_uses_the_selected_command_output_and_keeps_ctrl_c_out_of_the_shell() {
    let mut app = command_history_app();
    ctrl_c(&mut app);
    let effects = app.take_effects();
    assert!(effects.iter().any(|effect| matches!(effect, Effect::SetClipboard(text) if text == "inside needle one")));
    assert!(effects.iter().all(|effect| !matches!(effect, Effect::Write { .. })));
}

#[test]
fn searching_an_old_command_excludes_text_outside_its_exact_cell_range() {
    let mut app = command_history_app();
    enter(&mut app);
    app.paste("needle".into());
    let reply = request(&mut app).run().unwrap();
    app.session_search_reply(reply);
    let overlay = app.overlay.as_ref().unwrap();
    assert_eq!(overlay.shown.len(), 1);
    assert_eq!(overlay.selected_pick().unwrap().label, "inside needle one");
    ctrl_c(&mut app);
    let effects = app.take_effects();
    assert!(effects.iter().any(|effect| matches!(effect, Effect::SetClipboard(text) if text == "needle")));
    assert!(effects.iter().all(|effect| !matches!(effect, Effect::Write { .. })));
}

#[test]
fn a_session_search_result_activates_its_hidden_workspace() {
    let mut app = app();
    let pane = app.focused_pane().unwrap();
    app.terminal(pane).unwrap().lock().feed(b"needle in the other workspace");
    app.run(Action::NewWorkspace);
    app.paste("Other project".into());
    enter(&mut app);
    app.open_default_tab();
    assert_ne!(app.focused_pane(), Some(pane));
    app.run(Action::SearchSessions);
    app.paste("needle".into());
    let reply = request(&mut app).run().unwrap();
    app.session_search_reply(reply);
    assert_eq!(app.overlay.as_ref().unwrap().shown.len(), 1);
    enter(&mut app);
    assert_eq!(app.focused_pane(), Some(pane));
    assert_eq!(app.terminal(pane).unwrap().lock().selection_text().as_deref(), Some("needle"));
}

#[test]
fn a_hidden_saved_buffer_is_searchable_before_its_first_launch() {
    let mut original = app();
    original.focused_terminal().unwrap().lock().feed(b"recoverable output in the other workspace");
    original.run(Action::NewWorkspace);
    original.paste("New project".into());
    enter(&mut original);
    let saved = original.snapshot();
    let mut restored = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
    assert!(restored.restore(&saved));
    assert!(restored.focused_pane().is_none());
    restored.run(Action::SearchSessions);
    restored.paste("recoverable".into());
    let reply = request(&mut restored).run().unwrap();
    restored.session_search_reply(reply);
    assert_eq!(restored.overlay.as_ref().unwrap().shown.len(), 1);
    assert!(!restored.take_effects().iter().any(|effect| matches!(effect, Effect::Spawn { .. })));
    enter(&mut restored);
    assert_eq!(restored.focused_terminal().unwrap().lock().selection_text().as_deref(), Some("recoverable"));
}

#[test]
fn quick_select_copies_a_url_split_by_soft_wrap() {
    let mut app = app();
    let terminal = app.focused_terminal().unwrap();
    {
        let mut terminal = terminal.lock();
        terminal.resize(aster_vt::Size::new(18, 5));
        terminal.feed(b"https://example.test/long-path");
    }
    app.run(Action::QuickSelect);
    app.on_event(Event::Char('a'));
    assert!(app.take_effects().iter().any(|effect| matches!(effect, Effect::SetClipboard(text) if text == "https://example.test/long-path")));
}

#[test]
fn quick_open_keeps_the_path_and_editor_position() {
    let mut app = app();
    app.focused_terminal().unwrap().lock().feed(b"src/main.rs:42:7");
    app.run(Action::QuickOpen);
    app.on_event(Event::Char('a'));
    assert!(app.take_effects().iter().any(|effect| matches!(effect, Effect::OpenOutputPath { target, .. } if target == "src/main.rs:42:7")));
}

#[test]
fn quick_open_recognizes_one_quoted_path_with_spaces_and_a_suffix() {
    let mut app = app();
    app.focused_terminal().unwrap().lock().feed(br#""src/with spaces/main.rs":42:7"#);
    app.run(Action::QuickOpen);
    assert_eq!(app.quick_selection.as_ref().unwrap().targets.len(), 1);
    app.on_event(Event::Char('a'));
    assert!(app.take_effects().iter().any(|effect| matches!(effect, Effect::OpenOutputPath { target, .. } if target == "src/with spaces/main.rs:42:7")));
}

#[test]
fn quick_open_keeps_a_seeded_directory_separate_from_an_osc_report() {
    let mut app = app();
    let terminal = app.focused_terminal().unwrap();
    terminal.lock().set_cwd(Some("/initial".to_owned()));
    terminal.lock().feed(b"main.rs:42");
    app.run(Action::QuickOpen);
    app.on_event(Event::Char('a'));
    assert!(app.take_effects().iter().any(|effect| matches!(
        effect,
        Effect::OpenOutputPath { reported_cwd: None, initial_cwd: Some(cwd), .. } if cwd == "/initial"
    )));
    terminal.lock().feed(b"\x1b]7;file:///current\x07");
    app.run(Action::QuickOpen);
    app.on_event(Event::Char('a'));
    assert!(app.take_effects().iter().any(|effect| matches!(
        effect,
        Effect::OpenOutputPath { reported_cwd: Some(cwd), .. } if cwd == "/current"
    )));
}

#[test]
fn quick_select_rejects_a_label_when_the_output_changes_under_it() {
    let mut app = app();
    let terminal = app.focused_terminal().unwrap();
    terminal.lock().feed(b"https://old.example.test");
    app.run(Action::QuickSelect);
    terminal.lock().feed(b"\r\x1b[2Khttps://new.example.test");
    app.on_event(Event::Char('a'));
    assert!(app.take_effects().iter().all(|effect| !matches!(effect, Effect::SetClipboard(_))));
}

fn request(app: &mut App) -> crate::search_sessions::Request {
    app.request_session_search(app.clock() + Duration::from_secs(1));
    app.take_effects().into_iter().find_map(|effect| match effect {
        Effect::SearchSessions(request) => Some(request),
        _ => None,
    }).unwrap()
}

#[test]
fn session_search_finds_a_background_split_and_focuses_it() {
    let mut app = app();
    app.run(Action::SplitRight);
    let pane = app.focused_pane().unwrap();
    app.terminal(pane).unwrap().lock().feed(b"other pane: HELLO from history\r\n");
    app.run(Action::NewTab);
    app.run(Action::SearchSessions);
    app.paste("hello".into());
    let reply = request(&mut app).run().unwrap();
    app.session_search_reply(reply);
    let overlay = app.overlay.as_ref().unwrap();
    assert_eq!(overlay.shown.len(), 1);
    assert!(overlay.selected_pick().unwrap().label.contains("HELLO from history"));
    app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
    assert_eq!(app.focused_pane(), Some(pane));
    assert_eq!(app.terminal(pane).unwrap().lock().selection_text().as_deref(), Some("HELLO"));
}

#[test]
fn session_search_cancels_old_requests_and_restores_focus_on_escape() {
    let mut app = app();
    let pane = app.focused_pane();
    app.run(Action::SearchSessions);
    app.paste("old".into());
    let old = request(&mut app);
    app.paste(" new".into());
    let newest = request(&mut app);
    assert!(old.run().is_none());
    app.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
    assert!(newest.run().is_none());
    assert_eq!(app.focused_pane(), pane);
    assert!(app.overlay.is_none());
}

#[test]
fn session_search_highlights_the_full_match_across_a_scan_chunk_and_soft_wrap() {
    let mut app = app();
    let terminal = app.focused_terminal().unwrap();
    {
        let mut terminal = terminal.lock();
        terminal.resize(aster_vt::Size::new(8, 4));
        terminal.feed(b"prefixwrapped-marker\r\n");
        for _ in 0..126 {
            terminal.feed(b"filler\r\n");
        }
    }
    app.run(Action::SearchSessions);
    app.paste("wrapped-marker".into());
    let reply = request(&mut app).run().unwrap();
    app.session_search_reply(reply);
    assert_eq!(app.overlay.as_ref().unwrap().shown.len(), 1);
    app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
    assert_eq!(terminal.lock().selection_text().as_deref(), Some("wrapped-marker"));
}

#[test]
fn session_search_chunk_bounds_are_safe_after_a_pane_shrinks() {
    let app = app();
    let terminal = app.focused_terminal().unwrap();
    let mut terminal = terminal.lock();
    terminal.resize(aster_vt::Size::new(300, 40));
    assert_eq!(terminal.buffer_chunk_start(92, 27, 20), 13);
}

#[test]
fn neither_output_picker_sends_dropped_files_or_motion_to_the_shell() {
    let mut app = app();
    app.focused_terminal().unwrap().lock().feed(b"https://example.test\x1b[?1003h");
    for action in [Action::QuickSelect, Action::SearchSessions] {
        app.run(action);
        app.on_event(Event::MouseMove { x: 15.0, y: 55.0 });
        app.on_event(Event::DroppedFiles(vec!["secret.txt".into()]));
        assert!(app.take_effects().iter().all(|effect| !matches!(effect, Effect::Write { .. })));
        app.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
    }
}

fn quick_targets(text: &[u8], open: bool) -> Vec<String> {
    let app = app();
    let terminal = app.focused_terminal().unwrap();
    let mut terminal = terminal.lock();
    terminal.resize(aster_vt::Size::new(120, 10));
    terminal.feed(text);
    super::collect(super::Visible::capture(&terminal), open, &[]).into_iter().map(|target| target.text).collect()
}

#[test]
fn quick_select_combines_profile_patterns_skips_invalid_and_keeps_builtin_labels() {
    let mut app = app();
    let mut config = app.config.clone();
    config.quick_select.patterns = vec!["[".into(), r"ISSUE-\d{2,4}".into(), "example".into()];
    let profile = Profile { id: "custom:work".into(), command: "shell".into(), quick_select_patterns: vec![r"JOB_\d+".into()], ..Default::default() };
    config.profiles.push(profile.clone());
    assert_eq!(config.invalid_quick_select_patterns().cloned().collect::<Vec<_>>(), ["["]);
    app.set_config(config);
    app.open_tab(profile);
    app.focused_terminal().unwrap().lock().feed("界 ISSUE-42 https://example.test JOB_17".as_bytes());
    app.run(Action::QuickSelect);
    let targets = &app.quick_selection.as_ref().unwrap().targets;
    assert_eq!(targets.iter().map(|t| (t.text.as_str(), t.column)).collect::<Vec<_>>(), [("ISSUE-42", 3), ("https://example.test", 12), ("JOB_17", 33)]);
    app.on_event(Event::Char('d'));
    assert!(app.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(text) if text == "JOB_17")));
}

#[test]
fn quick_select_keeps_existing_urls_paths_and_hashes() {
    assert_eq!(quick_targets(b"see https://example.test/a and src/main.rs at 0123abcd.", false), ["https://example.test/a", "src/main.rs", "0123abcd"]);
}

#[test]
fn quick_select_finds_uuids_in_either_case_and_inside_braces() {
    assert_eq!(
        quick_targets(b"id 123E4567-e89b-12d3-A456-426614174000 and {00000000-0000-0000-0000-000000000000}", false),
        ["123E4567-e89b-12d3-A456-426614174000", "00000000-0000-0000-0000-000000000000"]
    );
    assert!(quick_targets(b"123e4567-e89b-12d3-a456-42661417400", false).is_empty());
}

#[test]
fn quick_select_finds_ipv4_and_ipv6_addresses_with_ports() {
    assert_eq!(
        quick_targets(b"listen 10.0.0.1:8080. peer 192.168.1.20, v6 [fe80::1]:443 and 2001:db8::42!", false),
        ["10.0.0.1:8080", "192.168.1.20", "[fe80::1]:443", "2001:db8::42"]
    );
}

#[test]
fn quick_select_rejects_lookalike_addresses() {
    assert_eq!(quick_targets(b"time 12:30:45 ver 1.2.3 bad 300.1.1.1 port 10.0.0.1:99999", false), Vec::<String>::new());
}

#[test]
fn quick_open_skips_uuids_and_bare_addresses() {
    assert_eq!(quick_targets(b"123e4567-e89b-12d3-a456-426614174000 10.0.0.1 src/lib.rs", true), ["src/lib.rs"]);
}

#[test]
fn quick_open_offers_addresses_with_a_port_as_web_pages() {
    assert_eq!(quick_targets(b"listening on 127.0.0.1:8080 and [::1]:3000, peer 10.0.0.1", true), ["127.0.0.1:8080", "[::1]:3000"]);
    assert_eq!(super::address_url("127.0.0.1:8080"), "http://127.0.0.1:8080");
    assert!(super::has_port("[fe80::1]:443") && !super::has_port("fe80::1") && !super::has_port("10.0.0.1"));
}

#[test]
fn masked_search_uses_full_context_for_results_and_selected_fragments() {
    let mut a = app();
    let mut config = a.config.clone();
    config.privacy.mask_secrets = crate::config::MaskSecrets::ScreenAndCopies;
    config.privacy.secret_patterns = vec!["prefix[a-z]+".into()];
    a.set_config(config);
    let text = format!("prefix{} needle", "s".repeat(48));
    a.focused_terminal().unwrap().lock().feed(text.as_bytes());
    a.run(Action::SearchSessions);
    a.paste("needle".into());
    let reply = request(&mut a).run().unwrap();
    a.session_search_reply(reply);
    let label = &a.overlay.as_ref().unwrap().selected_pick().unwrap().label;
    assert!(label.contains("needle") && !label.contains("sss"));
    a.close_overlay();
    {
        let term = a.focused_terminal().unwrap();
        let mut vt = term.lock();
        let start = vt.viewport_point(0, 10);
        let end = vt.viewport_point(0, 19);
        vt.start_selection(aster_vt::SelectionType::Simple, start, aster_vt::Side::Left);
        vt.update_selection(end, aster_vt::Side::Right);
    }
    a.open_search();
    assert!(!a.search.as_ref().unwrap().query.contains("sss"));
}

#[test]
fn masked_search_recomputes_highlight_bytes_after_replacement() {
    let mut a = command_history_app();
    let mut config = a.config.clone();
    config.privacy.mask_secrets = crate::config::MaskSecrets::ScreenAndCopies;
    config.privacy.secret_patterns = vec!["inside".into()];
    a.set_config(config);
    enter(&mut a);
    a.paste("needle".into());
    let reply = request(&mut a).run().unwrap();
    a.session_search_reply(reply);
    let o = a.overlay.as_ref().unwrap();
    let label = &o.selected_pick().unwrap().label;
    assert!(!label.contains("inside"));
    assert_eq!(&label[o.shown[0].1[0].clone()], "needle");
}

#[test]
fn quick_select_nested_addresses_dense_patterns_and_priority() {
    assert_eq!(quick_targets("界 [[[[::1]:80]".as_bytes(), false), ["[::1]:80"]);
    let mut a = app();
    let mut config = a.config.clone();
    config.quick_select.patterns = vec!["x+".into(), ".".into()];
    a.set_config(config);
    let term = a.focused_terminal().unwrap();
    term.lock().resize(aster_vt::Size::new(240, 60));
    term.lock().feed(format!("\x1b]8;;https://unit.test\x07x\x1b]8;;\x07xx{}]", "[".repeat(12_000)).as_bytes());
    a.run(Action::QuickSelect);
    let targets = &a.quick_selection.as_ref().unwrap().targets;
    assert_eq!(targets.len(), 180);
    assert_eq!(targets[0].text, "https://unit.test");
    assert_eq!(targets[1].column, 3);
    assert_eq!(targets[179].column, 181);
    assert_eq!(targets[179].text, "[");
    assert!(targets.windows(2).all(|p| p[0].label != p[1].label));
}

#[test]
fn session_search_tracks_scrolling_between_chunks_and_drops_reflowed_hits() {
    for shift in [20, 180, 0] {
        let mut app = app();
        let term = app.focused_terminal().unwrap();
        term.lock().resize(aster_vt::Size::new(128, 10));
        for n in 0..140 { term.lock().feed(format!("marker{n:03}\r\n").as_bytes()); }
        app.run(Action::NewTab);
        app.focused_terminal().unwrap().lock().feed(b"marker other");
        app.run(Action::SearchSessions);
        app.paste("marker".into());
        let mut changed = false;
        let reply = request(&mut app).run_chunks(|pane| {
            if changed || !Arc::ptr_eq(app.terminal(pane).unwrap(), &term) { return; }
            changed = true;
            if shift == 0 {
                term.lock().resize(aster_vt::Size::new(80, 10));
            } else {
                term.lock().feed(&b"later\r\n".repeat(shift));
            }
        }).unwrap();
        assert!(changed);
        app.session_search_reply(reply);
        let mut labels: Vec<_> = app.overlay.as_ref().unwrap().items.iter().map(|p| p.label.as_str()).collect();
        labels.sort_unstable();
        assert_eq!(labels.remove(0), "marker other");
        if shift == 0 {
            assert!(labels.is_empty());
        } else {
            assert_eq!(labels, (0..140).map(|n| format!("marker{n:03}")).collect::<Vec<_>>());
        }
    }
}

#[test]
fn session_search_revalidates_last_chunk_limit_and_delivery() {
    for (count, delayed) in [(40, false), (200, false), (40, true)] {
        let mut a = app();
        let term = a.focused_terminal().unwrap();
        term.lock().resize(aster_vt::Size::new(128, 10));
        term.lock().feed(&b"marker\r\n".repeat(count));
        a.run(Action::NewTab);
        a.focused_terminal().unwrap().lock().feed(b"marker other");
        a.run(Action::SearchSessions);
        a.paste("marker".into());
        let mut chunks = 0;
        let reply = request(&mut a).run_chunks(|pane| {
            if Arc::ptr_eq(a.terminal(pane).unwrap(), &term) {
                chunks += 1;
                if !delayed && chunks == count.div_ceil(64).min(3) { term.lock().resize(aster_vt::Size::new(80, 10)); }
            }
        }).unwrap();
        if delayed { term.lock().resize(aster_vt::Size::new(80, 10)); }
        a.session_search_reply(reply);
        let items = &a.overlay.as_ref().unwrap().items;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "marker other");
        assert!(a.session_search.due.is_some());
    }
}

#[test]
fn session_search_discards_replaced_terminal_and_replay() {
    for saved in [false, true] {
        let mut a = app();
        let id = a.focused_pane().unwrap();
        if saved {
            a.panes.get_mut(&id).unwrap().restore_buffer = Some(Arc::from(["marker".to_owned()]));
        } else {
            a.focused_terminal().unwrap().lock().feed(b"marker");
        }
        a.run(Action::SearchSessions);
        a.paste("marker".into());
        let reply = request(&mut a).run().unwrap();
        if saved {
            a.panes.get_mut(&id).unwrap().restore_buffer = Some(Arc::from(["changed".to_owned()]));
        } else {
            a.panes.get_mut(&id).unwrap().terminal = app().focused_terminal().unwrap().clone();
        }
        a.session_search_reply(reply);
        assert!(a.overlay.as_ref().unwrap().items.is_empty());
        assert!(a.session_search.due.is_some());
    }
}

#[test]
fn masked_session_search_reuses_boundary_text_and_maps_only_preview_rows() {
    use crate::search_previews::CAPTURED;
    let mut a = app();
    let mut config = a.config.clone();
    config.privacy.mask_secrets = crate::config::MaskSecrets::ScreenAndCopies;
    config.privacy.secret_patterns = vec!["prefix[a-z]+".into()];
    a.set_config(config);
    let term = a.focused_terminal().unwrap();
    let segment = format!("{}prefix{}needle ", " ".repeat(204 * 80 - 83), "s".repeat(70));
    term.lock().resize(aster_vt::Size::new(80, 10));
    term.lock().feed(segment.repeat(20).as_bytes());
    a.run(Action::SearchSessions);
    a.paste("needle".into());
    CAPTURED.set((0, 0));
    let reply = request(&mut a).run().unwrap();
    a.session_search_reply(reply);
    let items = &a.overlay.as_ref().unwrap().items;
    assert_eq!(items.len(), 20);
    assert!(items.iter().all(|p| !p.label.contains("sss")));
    let (built, cells) = CAPTURED.get();
    assert!(built == 1 && cells <= 20 * 80, "captures {built} cells {cells} bytes {}", cells * size_of::<aster_vt::buffer_text::LogicalCell>());
}

#[test]
fn quick_select_materializes_only_accepted_paths_after_overlap_and_filtering() {
    use super::{COPIES, Visible, collect};
    let select = |text: String, open, patterns: &[regex::Regex]| {
        let cells = (0..text.chars().count()).map(|i| (i / 240, i % 240)).collect();
        COPIES.set(0);
        let lines = vec![aster_vt::buffer_text::VisibleLine { text, cells }];
        let links = if open { vec![] } else { vec![(0, 0, "https://unit.test".to_owned())] };
        let result = collect(Visible { lines, links, seq: 0 }, open, patterns);
        if !open { assert_eq!(result[0].text, "https://unit.test"); }
        (result, COPIES.get())
    };
    let (dense, first) = select("a.rs ".repeat(2400), false, &[]);
    assert_eq!(dense.len(), 180);
    for (i, target) in dense.iter().enumerate() {
        assert_eq!(target.line * 240 + target.column, i * 5);
        assert_eq!(target.label.as_bytes(), [super::KEYS[i / 26], super::KEYS[i % 26]]);
    }
    let path = format!("界/{}.txt", "x".repeat(12000));
    let (quoted, second) = select(format!("\"{path}\":2:3"), false, &[regex::Regex::new(".").unwrap()]);
    assert_eq!(quoted.len(), 2);
    assert_eq!(quoted[1].text, format!("{path}:2:3"));
    let (filtered, third) = select("abcdef0 ".repeat(1000) + &"a.rs ".repeat(2400), true, &[]);
    assert_eq!(filtered.len(), 180);
    assert!(filtered.iter().all(|target| target.text == "a.rs"));
    assert_eq!([first, second, third], [180, 2, 180]);
}

#[test]
fn quoted_locations_match_the_joined_path_before_copying() {
    for input in [r#""a.rs:5":7"#, r#""a.rs":0"#, r#""a.rs":3:4"#, r#""a.rs":4294967296"#, r#""a.rs":0:2"#, r#""x/y":0"#, r#""界.rs(1,2)""#] {
        let joined = input.replace('"', "");
        let path = crate::file_location::split(&joined).0;
        let expected = (path.contains('/') || super::has_file_suffix(path)).then_some(joined);
        let actual = super::quoted_paths(input).next().map(|candidate| candidate.materialize(input));
        assert_eq!(actual, expected, "{input}");
    }
}

#[test]
fn session_and_command_search_preserve_matches_at_the_exact_chunk_seam() {
    for command in [false, true] {
        for (regex, marker, query) in [(false, "XYZW", "XYZW"), (true, "界ZW", "界Z[W]")] {
            let mut a = app();
            a.config.terminal.search_options.regex = regex;
            let term = a.focused_terminal().unwrap();
            {
                let mut vt = term.lock();
                vt.resize(aster_vt::Size::new(80, 10));
                if command { vt.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07emit\r\n\x1b]133;C\x07"); }
                vt.feed(&[b'a'; 78]);
                vt.feed(marker.as_bytes());
                vt.feed(&vec![b'b'; 204 * 80 - 4]);
                if command { vt.feed(b"\x1b]133;D;0\x07"); }
            }
            if command { a.run(Action::CommandHistory); enter(&mut a); } else { a.run(Action::SearchSessions); }
            a.paste(query.into());
            let mut chunks = 0;
            let reply = request(&mut a).run_chunks(|_| {
                chunks += 1;
                if chunks == 1 { term.lock().feed(b"\r\nmore\r\n"); }
            }).unwrap();
            assert!(chunks > 1);
            a.session_search_reply(reply);
            assert_eq!(a.overlay.as_ref().unwrap().shown.len(), 1, "command={command} regex={regex}");
            enter(&mut a);
            assert_eq!(term.lock().selection_text().as_deref(), Some(marker));
        }
    }
}

#[test]
fn session_result_keeps_match_after_wide_text() {
    let mut a = app();
    let terminal = a.focused_terminal().unwrap();
    terminal.lock().resize(aster_vt::Size::new(120, 4));
    terminal.lock().feed(format!("{}e\u{301}needle", "界".repeat(40)).as_bytes());
    a.run(Action::SearchSessions);
    a.paste("needle".into());
    let reply = request(&mut a).run().unwrap();
    a.session_search_reply(reply);
    let pick = a.overlay.as_ref().unwrap().selected_pick().unwrap();
    assert!(pick.label.ends_with("e\u{301}needle"));
    enter(&mut a);
    assert_eq!(terminal.lock().selection_text().as_deref(), Some("needle"));
}

#[test]
fn command_picker_formats_times_after_unlocking_terminal() {
    thread_local! {
        static SOURCE: std::cell::RefCell<Option<crate::app::Shared>> = const { std::cell::RefCell::new(None) };
        static COUNTS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0,0)) };
    }
    let mut a = app();
    let terminal = a.focused_terminal().unwrap();
    let pane = a.focused_pane().unwrap();
    terminal.lock().feed(b"\x1b]133;A\x07$ \x1b]133;B\x07run\r\n\x1b]133;C\x07output\r\n\x1b]133;D;0\x07".repeat(32).as_slice());
    SOURCE.set(Some(terminal));
    a.local_hms = |_| {
        let locked = SOURCE.with_borrow(|slot| slot.as_ref().unwrap().try_lock_unfair().is_none());
        let (calls, busy) = COUNTS.get();
        COUNTS.set((calls + 1, busy + usize::from(locked)));
        Some([1, 2, 3])
    };
    let (_, picks) = a.command_history_picks(pane);
    SOURCE.set(None);
    assert_eq!(picks.len(), 32);
    assert_eq!(COUNTS.get(), (32, 0));
    assert!(picks.iter().all(|p| p.hint.starts_with("01:02:03")));
}

#[test]
fn compact_command_search_keeps_combining_marks_scope_and_navigation() {
    for masked in [false, true] {
        let mut a = app();
        if masked {
            let mut config = a.config.clone();
            config.privacy.mask_secrets = crate::config::MaskSecrets::ScreenAndCopies;
            config.privacy.secret_patterns = vec!["prefix".into()];
            a.set_config(config);
        }
        let terminal = a.focused_terminal().unwrap();
        terminal.lock().feed("\x1b]133;A\x07$ \x1b]133;B\x07emit\r\noutside e \x1b]133;C\x07prefix 界x\u{301} end\x1b]133;D;0\x07 outside x".as_bytes());
        a.run(Action::CommandHistory);
        enter(&mut a);
        a.paste("x".into());
        let reply = request(&mut a).run().unwrap();
        a.session_search_reply(reply);
        let overlay = a.overlay.as_mut().unwrap();
        assert_eq!(overlay.shown.len(), 2);
        overlay.select(0);
        let label = &overlay.selected_pick().unwrap().label;
        assert_eq!(label.contains("prefix"), !masked);
        assert!(!label.contains("outside"));
        assert_eq!(&label[overlay.shown[0].1[0].clone()], "x\u{301}");
        enter(&mut a);
        assert_eq!(terminal.lock().selection_text().as_deref(), Some("x\u{301}"));
    }
}

#[test]
fn deferred_command_preview_only_highlights_direct_matches() {
    for invert in [false, true] {
        let mut a = app();
        let mut config = a.config.clone();
        config.privacy.mask_secrets = crate::config::MaskSecrets::ScreenAndCopies;
        a.set_config(config);
        a.focused_terminal().unwrap().lock().feed(b"\x1b]133;A\x07$ \x1b]133;B\x07emit\r\n\x1b]133;C\x07first\r\ntarget\r\nlast\r\n\x1b]133;D;0\x07");
        a.run(Action::CommandHistory);
        enter(&mut a);
        a.paste("target".into());
        let key = Key::Char(if invert { 'V' } else { 'C' });
        a.on_event(Event::Key { key, mods: Mods { alt: true, ..Mods::NONE }, pressed: true });
        let reply = request(&mut a).run().unwrap();
        a.session_search_reply(reply);
        let o = a.overlay.as_ref().unwrap();
        assert_eq!(o.shown.len(), if invert { 2 } else { 3 });
        assert_eq!(o.shown.iter().filter(|(_, spans)| !spans.is_empty()).count(), usize::from(!invert));
    }
}
