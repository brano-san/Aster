use super::*;
use crate::config::Config;
use crate::profile::Profile;
use std::sync::Arc;

fn app(titles: bool) -> (App, PaneId) {
    let mut config = Config::default();
    config.appearance.pane_titles = titles;
    let mut a = App::new(config, vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.take_effects();
    (a, pane)
}

fn requests(a: &mut App) -> Vec<(String, u64)> {
    a.take_effects().into_iter().filter_map(|e| if let Effect::GitStatus { dir, request, .. } = e { Some((dir, request)) } else { None }).collect()
}

#[test]
fn branches_are_requested_when_the_folder_changes_or_a_command_finishes() {
    let (mut a, pane) = app(true);
    a.terminal(pane).unwrap().lock().feed(b"\x1b]7;file:///work/repo\x07");
    a.woken();
    let first = requests(&mut a);
    assert_eq!(first.len(), 1);
    a.woken();
    assert!(requests(&mut a).is_empty());
    a.set_git_status(pane, first[0].1, Some(GitInfo { branch: "main".into(), dirty: true }));
    assert_eq!(a.pane_git(pane).map(GitInfo::label).as_deref(), Some("\u{2387} main*"));
    a.terminal(pane).unwrap().lock().feed(b"\x1b]133;C\x07\x1b]133;D;0\x07");
    a.woken();
    assert_eq!(requests(&mut a)[0].0, first[0].0);
    a.terminal(pane).unwrap().lock().feed(b"\x1b]7;file:///work/other\x07");
    a.woken();
    assert_eq!(requests(&mut a).len(), 1);
    assert!(a.pane_git(pane).is_none());
    a.set_git_status(pane, first[0].1, Some(GitInfo { branch: "stale".into(), dirty: false }));
    assert!(a.pane_git(pane).is_none());
}

#[test]
fn nothing_is_requested_without_pane_titles() {
    let (mut a, pane) = app(false);
    a.terminal(pane).unwrap().lock().feed(b"\x1b]7;file:///work/repo\x07");
    a.woken();
    assert!(requests(&mut a).is_empty());
}

#[test]
fn branch_output_is_validated() {
    assert_eq!(parse_branch("main\n").as_deref(), Some("main"));
    assert_eq!(parse_branch(""), None);
    assert_eq!(parse_branch("fatal: not a repo"), None);
}

#[test]
fn older_status_cannot_overwrite_a_newer_result_in_the_same_directory() {
    let (mut a, pane) = app(true);
    a.terminal(pane).unwrap().lock().feed(b"\x1b]7;file:///work/repo\x07");
    a.woken();
    let first = requests(&mut a);
    a.terminal(pane).unwrap().lock().feed(b"\x1b]133;C\x07\x1b]133;D;0\x07");
    a.woken();
    let second = requests(&mut a);
    a.set_git_status(pane, second[0].1, Some(GitInfo { branch: "new".into(), dirty: true }));
    a.set_git_status(pane, first[0].1, None);
    assert_eq!(a.pane_git(pane).map(|info| info.branch.as_str()), Some("new"));
}
