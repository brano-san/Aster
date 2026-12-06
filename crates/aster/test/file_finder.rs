use super::*;
use std::cell::Cell;

#[test]
fn git_index_is_relative_to_the_pane_folder_within_the_worktree() {
    #[cfg(windows)]
    type Native = aster_platform_windows::Windows;
    #[cfg(target_os = "linux")]
    type Native = aster_platform_linux::Linux;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp").join(format!("finder-git-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let cwd = repo.join("nested");
    fs::create_dir_all(&cwd).unwrap();
    let init = Command::new("git").current_dir(&repo).args(["init", "--quiet"]).status();
    if init.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::NotFound) { fs::remove_dir_all(&repo).unwrap(); return; }
    assert!(init.unwrap().success());
    fs::write(cwd.join("cli.rs"), b"tracked").unwrap();
    fs::write(repo.join("outside"), b"outside").unwrap();
    assert!(Command::new("git").current_dir(&repo).args(["add", "--", "nested/cli.rs", "outside"]).status().unwrap().success());
    let root = crate::git_info::root::<Native>(cwd.to_str().unwrap()).unwrap();
    let files = git_files::<Native>(Path::new(&root), &cwd, &AtomicU64::new(1)).unwrap();
    assert_eq!(files, ["cli.rs"]);
    fs::remove_dir_all(&repo).unwrap();
    assert!(files.iter().all(|f| !Path::new(f).is_absolute() && !f.starts_with("..")));
}

#[test]
fn finder_ranks_segment_starts_and_consecutive_letters_and_cancels_stale_work() {
    let paths = ["a/floor_buffer.rs", "b/fb.rs", "c/wafflebox.rs"].map(str::to_owned);
    let mut ranked = Vec::new();
    search(Path::new("."), &paths, "fb", || false, |hits| ranked.extend(hits)).unwrap();
    assert_eq!(ranked[0].relative, "b/fb.rs");
    assert_eq!(ranked[1].relative, "a/floor_buffer.rs");
    let visits = Cell::new(0);
    search(Path::new("."), &paths, "fb", || { visits.set(visits.get() + 1); visits.get() == 2 }, |_| panic!("stale result")).unwrap();
    assert_eq!(visits.get(), 2);
}

#[test]
fn walker_and_content_search_skip_excluded_directories_binary_and_oversized_files() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp").join(format!("finder-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&base).unwrap();
    for dir in [".git", ".hidden", "target", "node_modules", "src"] {
        fs::create_dir(base.join(dir)).unwrap();
        fs::write(base.join(dir).join("code.txt"), b"one\nhello 12\nhello 34").unwrap();
    }
    fs::write(base.join("binary"), b"hello 55\0").unwrap();
    fs::File::create(base.join("big")).unwrap().set_len(CONTENT_LIMIT + 1).unwrap();
    let list = walk(&base, || false).unwrap();
    assert_eq!(list.len(), 3);
    let mut hits = vec![];
    search(&base, &list, ">hello [0-9]+", || false, |batch| hits.extend(batch)).unwrap();
    assert_eq!(hits.iter().map(|h| h.detail.as_str()).collect::<Vec<_>>(), ["2 · hello 12", "3 · hello 34"]);
    assert!(hits.iter().all(|h| h.relative.ends_with("code.txt")));
    assert!(walk(&base, || true).unwrap().is_empty());
    fs::remove_dir_all(base).unwrap();
}
