use super::*;
#[cfg(windows)]
type Native = aster_platform_windows::Windows;
#[cfg(target_os = "linux")]
type Native = aster_platform_linux::Linux;

#[test]
fn nul_status_keeps_both_paths_for_a_rename() {
    let rows = parse(b"R  new name\0old name\0 M other\0").unwrap();
    assert_eq!(rows[0].old.as_deref(), Some(Path::new("old name")));
    assert_eq!(rows[0].path, Path::new("new name"));
    assert_eq!(rows[1].status, *b" M");
    assert!(parse(b"?? ../outside\0").is_err());
}

#[test]
fn real_git_index_worktree_and_untracked_changes_have_separate_diff_inputs() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp").join(format!("diff-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&base).unwrap();
    git::<Native>(&base, &["init", "--quiet"], &[], false).unwrap();
    std::fs::write(base.join("tracked.txt"), "staged\n").unwrap();
    git::<Native>(&base, &["add", "--", "tracked.txt"], &[], false).unwrap();
    std::fs::write(base.join("tracked.txt"), "changed\n").unwrap();
    std::fs::write(base.join("new.txt"), "new\n").unwrap();
    let target = Target { cwd: Some(base.clone()), pid: None, fallback: None };
    let ResultData::Files(root, changes) = read::<Native>(Job::List(target)).unwrap() else { panic!() };
    assert_eq!(changes.len(), 2);
    for file in changes {
        let untracked = file.status == *b"??";
        let ResultData::Patch(lines) = read::<Native>(Job::Patch(root.clone(), file)).unwrap() else { panic!() };
        if untracked { assert!(lines.iter().any(|l| l == "+new")); }
        else { for line in ["+staged", "-staged", "+changed"] { assert!(lines.iter().any(|l| l == line)); } }
    }
}

#[test]
fn malformed_status_reports_a_typed_error() {
    assert!(matches!(parse(b"?"), Err(DiffError::Status)));
}

#[test]
fn closing_diff_view_cancels_child_and_both_readers() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let result = crate::command_output::within(std::time::Duration::from_secs(30), || true, || {
        git::<Native>(dir, &["--version"], &[], false)
    });
    assert!(result.is_err());
}
