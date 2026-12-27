use super::*;
use crate::Native;
use crate::test_dir::TestDir;
use aster_core::git_diff::{Job, ResultData, Target};
use std::path::PathBuf;

fn run(dir: &Path, args: &[&str]) {
    assert!(Command::new("git").arg("-C").arg(dir).args(args).status().unwrap().success(), "{args:?}");
}

fn repository(label: &str) -> Option<(TestDir, PathBuf, String)> {
    crate::prerequisite::prerequisite(Command::new("git").arg("--version").output().ok(), "git")?;
    let base = TestDir::new(label);
    let repo = base.join("repo");
    std::fs::create_dir(&repo).unwrap();
    run(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("file.txt"), "one\n").unwrap();
    run(&repo, &["add", "--", "file.txt"]);
    run(&repo, &["-c", "user.name=Aster Test", "-c", "user.email=aster-test@example.invalid", "commit", "--quiet", "-m", "first"]);
    std::fs::write(repo.join("file.txt"), "two\n").unwrap();
    let marker = base.join("ran");
    let hook = format!("echo x >> '{}'; false", marker.to_str().unwrap().trim_start_matches(r"\\?\").replace('\\', "/"));
    let _ = std::fs::remove_file(&marker);
    Some((base, repo, hook))
}

fn plain(path: &Path) -> &str { path.to_str().unwrap().trim_start_matches(r"\\?\") }

#[test]
fn reading_a_repository_does_not_run_the_monitor_it_names() {
    let Some((base, repo, hook)) = repository("git-monitor") else { return };
    run(&repo, &["config", "core.fsmonitor", &hook]);
    run(&repo, &["status", "--porcelain"]);
    let marker = base.join("ran");
    assert!(marker.exists());
    std::fs::remove_file(&marker).unwrap();
    let repo = Path::new(plain(&repo));
    let info = crate::git_info::read::<Native>(repo.to_str().unwrap(), Default::default()).unwrap();
    assert_eq!((info.branch.as_str(), info.dirty), ("main", true));
    assert!(!marker.exists());
    let target = Target { cwd: Some(repo.to_owned()), pid: None, fallback: None };
    let ResultData::Files(root, changes) = crate::git_diff::run::<Native>(Job::List(target), || false).unwrap() else { panic!() };
    assert_eq!(changes.len(), 1);
    let ResultData::Patch(lines) = crate::git_diff::run::<Native>(Job::Patch(root, changes[0].clone()), || false).unwrap() else { panic!() };
    assert!(lines.iter().any(|line| line == "+two"));
    assert!(!marker.exists());
    let mut list = reading::<Native>(repo);
    list.args(["ls-files", "-co", "--exclude-standard"]);
    let output = crate::command_output::run::<Native>(list).unwrap();
    assert_eq!(output.stdout, b"file.txt\n");
    assert!(!marker.exists());
}

#[test]
fn reading_changes_leaves_configured_filters_inactive() {
    let Some((base, repo, hook)) = repository("git-filter") else { return };
    std::fs::write(repo.join(".git/info/attributes"), "*.txt filter=Local.Test\n").unwrap();
    run(&repo, &["config", "filter.Local.Test.clean", &hook]);
    let marker = base.join("ran");
    run(&repo, &["status", "--porcelain"]);
    assert!(marker.exists());
    std::fs::remove_file(&marker).unwrap();
    let repo = Path::new(plain(&repo));
    for driver in ["clean", "process"] {
        run(repo, &["config", &format!("filter.Local.Test.{driver}"), &hook]);
        let info = crate::git_info::read::<Native>(plain(repo), Default::default());
        assert!(!marker.exists(), "{driver} during branch status");
        assert!(info.unwrap().dirty);
        let target = Target { cwd: Some(repo.to_owned()), pid: None, fallback: None };
        let result = crate::git_diff::run::<Native>(Job::List(target), || false);
        assert!(!marker.exists(), "{driver} during the file list");
        let ResultData::Files(root, changes) = result.unwrap() else { panic!() };
        let change = changes.into_iter().find(|change| change.path == Path::new("file.txt")).unwrap();
        let result = crate::git_diff::run::<Native>(Job::Patch(root, change), || false);
        assert!(!marker.exists(), "{driver} during the patch");
        let ResultData::Patch(lines) = result.unwrap() else { panic!() };
        assert!(lines.iter().any(|line| line == "+two"));
    }
}

#[test]
fn a_repository_stored_as_plain_files_is_not_entered() {
    let Some((_base, repo, hook)) = repository("git-bare") else { return };
    let inner = repo.join("inner");
    std::fs::create_dir(&inner).unwrap();
    run(&inner, &["init", "--quiet", "--bare"]);
    std::fs::write(inner.join("config"), format!("[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tworktree = \"{}\"\n\tfsmonitor = \"{hook}\"\n", plain(&repo).replace('\\', "/"))).unwrap();
    assert!(crate::git_info::root::<Native>(plain(&repo)).is_some());
    assert_eq!(crate::git_info::root::<Native>(plain(&inner)), None);
}
