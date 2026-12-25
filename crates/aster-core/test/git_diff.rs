use super::*;
use crate::{config::Config, keymap::Action, profile::Profile};

fn request(app: &mut App) -> (PaneId, u64, Job) {
    app.take_effects().into_iter().find_map(|e| if let Effect::ReadGit { pane, version, job } = e { Some((pane, version, job)) } else { None }).unwrap()
}

#[test]
fn git_view_coalesces_selections_opens_the_file_and_restores_its_split() {
    let app = || App::new(Config::default(), vec![Profile::new("shell", "Shell", "sh", &[])], true, None, std::sync::Arc::new(|| {}));
    let mut a = app();
    a.open_default_tab();
    a.run(Action::GitDiff);
    let (pane, version, _) = request(&mut a);
    let root = PathBuf::from("repo");
    let files = ["a.txt", "b.txt"].map(|p| Change { status: *b" M", path: p.into(), old: None });
    a.git_view_ready(pane, version, Ok(ResultData::Files(root.clone(), files.to_vec())));
    let (_, first, _) = request(&mut a);
    a.git_view_key(Key::Down, Mods::NONE);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::ReadGit { .. })));
    a.git_view_ready(pane, first, Ok(ResultData::Patch(vec!["obsolete".into()])));
    let (_, second, job) = request(&mut a);
    assert!(matches!(job, Job::Patch(_, file) if file.path == files[1].path));
    a.git_view_ready(pane, second, Ok(ResultData::Patch(vec!["+line".into()])));
    assert_eq!(a.git_views[&pane].lines, ["+line"]);
    a.git_view_key(Key::Enter, Mods::NONE);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::ViewFile { path, .. } if path == &root.join("b.txt"))));
    a.run(Action::OpenOutputInSplit);
    let state = a.snapshot();
    let mut b = app();
    b.restore(&state);
    assert_eq!(b.tabs[0].root.panes().len(), 2);
    assert!(matches!(request(&mut b).2, Job::List(Target { cwd: Some(path), .. }) if path == root));
}

#[test]
fn a_folder_outside_a_repository_is_named_without_the_command_error() {
    crate::i18n::set_language("en");
    let mut a = App::new(Config::default(), vec![Profile::new("shell", "Shell", "sh", &[])], true, None, std::sync::Arc::new(|| {}));
    a.open_default_tab();
    a.run(Action::GitDiff);
    let (pane, version, _) = request(&mut a);
    a.git_view_ready(pane, version, Ok(ResultData::NoRepository));
    assert_eq!(a.git_views[&pane].notice, "This folder is not in a Git repository");
}
