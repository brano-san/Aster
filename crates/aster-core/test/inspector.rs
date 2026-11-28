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
    let text = a.inspector_text().unwrap();
    assert!(text.contains("profile                A (local:a)"), "{text}");
    assert!(text.contains("title                  build"), "{text}");
    assert!(text.contains("progress               Normal 40%"), "{text}");
    assert!(text.contains("BRACKETED_PASTE"), "{text}");
    let tabs = a.tabs.len();
    a.run(Action::TerminalInspector);
    assert_eq!(a.tabs.len(), tabs + 1);
    assert!(a.tab_title(a.active).starts_with("Inspector: "));
}

#[test]
fn a_finished_process_no_longer_shows_tab_progress() {
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    a.terminal(pane).unwrap().lock().feed(b"\x1b]9;4;3\x07");
    assert!(a.tab_progress(a.active).is_some());
    a.exited(pane, Some(0));
    if a.tabs.get(a.active).is_some_and(|tab| tab.root.contains(pane)) {
        assert!(a.tab_progress(a.active).is_none());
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
