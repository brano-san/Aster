use crate::app::App;
use crate::config::Config;
use crate::keymap::Action;
use crate::profile::Profile;
use std::sync::Arc;

#[test]
fn the_inspector_describes_the_focused_terminal_in_a_viewer_tab() {
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    a.terminal(pane).unwrap().lock().feed(b"\x1b]0;build\x07\x1b]9;4;1;40\x07\x1b[?2004h");
    a.woken();
    let text = a.inspector_text(pane).unwrap();
    assert!(text.contains("profile                A (local:a)"), "{text}");
    assert!(text.contains("title                  build"), "{text}");
    assert!(text.contains("progress               Normal 40%"), "{text}");
    assert!(text.contains("BRACKETED_PASTE"), "{text}");
    let tabs = a.tabs.len();
    a.run(Action::TerminalInspector);
    assert_eq!(a.tabs.len(), tabs + 1);
    assert!(a.tab_title(a.active).starts_with("Inspector: "));
    let viewer = a.focused_pane().unwrap();
    let due = a.inspector_deadline().unwrap();
    a.terminal(pane).unwrap().lock().feed(b"\x1b]2;live title\x07");
    let before = a.terminal(viewer).unwrap().lock().seq();
    a.refresh_inspectors(due - std::time::Duration::from_millis(1));
    assert_eq!(a.terminal(viewer).unwrap().lock().seq(), before);
    a.refresh_inspectors(due);
    assert!(a.terminal(viewer).unwrap().lock().buffer_text().contains("OSC 2 live title"));
    a.run(Action::InspectorRecord);
    assert!(a.inspector_recording(viewer));
    a.run(Action::InspectorExport);
    assert!(a.take_effects().iter().any(|e| matches!(e, crate::app::Effect::ExportInspection { source, viewer: id } if *source == pane && *id == viewer)));
    a.release_pane(viewer);
    assert_eq!(a.terminal(pane).unwrap().lock().inspection_log().count(), 0);
}

#[test]
fn a_finished_process_no_longer_shows_tab_progress() {
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    a.terminal(pane).unwrap().lock().feed(b"\x1b]9;4;3\x07");
    assert!(a.tab_frame(a.active).progress.is_some());
    a.exited(pane, Some(0));
    if a.tabs.get(a.active).is_some_and(|tab| tab.root.contains(pane)) {
        assert!(a.tab_frame(a.active).progress.is_none());
    }
}

#[test]
fn safe_mode_and_file_profiles_reach_the_window() {
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.notify_safe_mode();
    assert_eq!(a.tab_toast.as_ref().unwrap().text, "Safe mode: extensions are turned off for this session");
    let mut extra = Profile::new("file:hosts:box", "Box", "ssh", &[]);
    extra.ssh = Some("me@box".into());
    a.set_detected_profiles(vec![Profile::new("local:a", "A", "a.exe", &[]), extra]);
    assert!(a.find_profile("file:hosts:box").is_some());
}

#[test]
fn inspector_count_and_single_command_follow_retained_history() {
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let id = app.focused_pane().unwrap();
    let terminal = app.terminal(id).unwrap().clone();
    terminal.lock().feed(b"\x1b]133;A\x07$ \x1b]133;B\x07first\r\n\x1b]133;C\x07one\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07second\r\n\x1b]133;C\x07two\r\n\x1b]133;D;1\x07");
    assert!(app.inspector_text(id).unwrap().contains("on, 2 commands"));
    let entries = terminal.lock().command_history();
    let second = entries.iter().find(|e| e.command == "second").unwrap();
    app.export_command_markdown(id, &second.id.to_string());
    assert!(app.take_effects().iter().any(|e| matches!(e, crate::app::Effect::OpenText { text, .. } if text.contains("second") && text.contains("two") && !text.contains("first"))));
    let before = app.tabs.len();
    app.open_command_in_tab(id, &second.id.to_string());
    assert_eq!(app.tabs.len(), before + 1);
    let output = app.focused_terminal().unwrap().lock().buffer_text();
    assert!(output.contains("two") && !output.contains("one"));
    for action in [App::export_command_markdown, App::open_command_in_tab] {
        app.tab_toast = None;
        action(&mut app, id, &u64::MAX.to_string());
        assert!(app.tab_toast.is_some());
        assert_eq!(app.tabs.len(), before + 1);
        assert!(app.take_effects().iter().all(|e| !matches!(e, crate::app::Effect::OpenText { .. })));
    }
}
