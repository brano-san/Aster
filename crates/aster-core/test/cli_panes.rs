use super::*;
use crate::config::Config;

#[test]
fn cli_lists_panes_reads_the_tail_and_opens_recent_and_tcp_profiles() {
    let profiles = vec![Profile::new("one", "One", "one", &[]), Profile::new("two", "Two", "two", &[])];
    let mut a = App::new(Config::default(), profiles, true, None, Arc::new(|| {}));
    a.open_named_profile("one");
    a.open_named_profile("two");
    assert_eq!(a.cli_recent().iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["two", "one"]);
    assert!(a.open_recent_profile(2));
    let pane = a.focused_pane().unwrap();
    a.terminal(pane).unwrap().lock().feed(b"alpha\r\nbeta");
    let row = a.cli_panes().into_iter().find(|p| p.id == pane).unwrap();
    assert_eq!(row.profile, "One");
    assert_eq!(row.text(Some(1)), "beta");
    assert_eq!(row.text(Some(0)), "");
    assert!(a.cli_quick_connect(Provider::Tcp, "localhost:8080"));
    assert!(!a.cli_quick_connect(Provider::Tcp, "ssh://example.test"));
}

#[test]
fn private_panes_are_absent_from_cli_listing_and_text_lookup() {
    let mut profile = Profile::new("private", "Private", "shell", &[]);
    profile.private = true;
    let mut app = App::new(Config::default(), vec![profile], true, None, Arc::new(|| {}));
    app.open_named_profile("private");
    let private = app.focused_pane().unwrap();
    assert!(app.cli_panes().iter().all(|p| p.id != private));
}
