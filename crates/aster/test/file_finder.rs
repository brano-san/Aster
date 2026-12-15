use super::*;
use std::cell::Cell;

struct Repository(PathBuf);

impl Repository {
    fn new() -> Self {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("aster-finder-{}-{stamp}",std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Repository {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

#[test]
fn git_index_is_relative_to_the_pane_folder_within_the_worktree() {
    #[cfg(windows)]
    type Native = aster_platform_windows::Windows;
    #[cfg(target_os = "linux")]
    type Native = aster_platform_linux::Linux;
    let repository = Repository::new();
    let repo = repository.0.as_path();
    let cwd = repo.join("nested");
    fs::create_dir_all(&cwd).unwrap();
    let init = Command::new("git").current_dir(repo).args(["init", "--quiet"]).status();
    if init.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::NotFound) { return; }
    assert!(init.unwrap().success());
    fs::write(cwd.join("cli.rs"), b"tracked").unwrap();
    fs::write(repo.join("outside"), b"outside").unwrap();
    assert!(Command::new("git").current_dir(repo).args(["add", "--", "nested/cli.rs", "outside"]).status().unwrap().success());
    let root = crate::git_info::root::<Native>(cwd.to_str().unwrap()).unwrap();
    let files = git_files::<Native>(Path::new(&root), &cwd, &AtomicU64::new(1)).unwrap();
    assert_eq!(files, ["cli.rs"]);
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

#[test]
fn temporary_repository_is_removed_on_unwind() {
    let path = {
        let repo = Repository::new();
        let path = repo.0.clone();
        let result = std::panic::catch_unwind(move || {
            let _guard = repo;
            panic!("test interrupted");
        });
        assert!(result.is_err());
        path
    };
    assert_eq!(path.parent(),Some(std::env::temp_dir().as_path()));
    assert!(!path.exists());
}

#[test]
fn reader_error_waits_for_the_index_process_before_returning() {
    let mut child = Command::new(std::env::current_exe().unwrap()).arg("--list")
        .stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    let result = finish_index(&mut child, Err(DiffError::Reader), &AtomicU64::new(1));
    let waited = child.stdin.is_none();
    child.wait().unwrap();
    assert!(matches!(result, Err(DiffError::Reader)));
    assert!(waited);
}

#[test]
fn ranking_all_matching_paths_allocates_only_for_the_best_results() {
    let paths = (0..FILE_LIMIT).map(|id| format!("src/core/{id:06}")).collect::<Vec<_>>();
    let mut best = Vec::new();
    let (calls, _, bytes) = crate::session_writer::allocations(|| {
        search(Path::new("."), &paths, "srccore/", || false, |hits| best = hits).unwrap();
    });
    eprintln!("MEASURE ranked={} winners={} allocations={calls} bytes={bytes}", paths.len(), best.len());
    assert!(calls < RESULT_LIMIT * 2);
    assert_eq!(best.len(), RESULT_LIMIT);
    assert!(best.iter().zip(&paths).all(|(hit, path)| &hit.relative == path));
}

#[test]
fn scores_match_highlighted_rank_for_empty_unicode_and_ties() {
    let paths = ["é/Ab", "test/a", "test/b", "É/ab", "test/a"].map(str::to_owned);
    for query in ["", "é", "a", "missing"] {
        let mut expected = paths.iter().enumerate().filter_map(|(i, path)| {
            Some((std::cmp::Reverse(aster_core::fuzzy::fuzzy(query, path)?.score), i))
        }).collect::<Vec<_>>();
        expected.sort();
        search(Path::new("."), &paths, query, || false, |hits| {
            assert!(hits.iter().map(|hit| &hit.relative).eq(expected.iter().map(|(_, i)| &paths[*i])));
        }).unwrap();
    }
}
