use super::*;

#[test]
fn suggestions_single_refresh() {
    let cache = Mutex::new(None);
    let mut blocked = 0;
    let mut scans = 0;
    for key in ["a", "b"] {
        for _ in 0..100 {
            let result = lookup("buil", &cache, key.as_ref(), "ext".as_ref(), |path, _| {
                scans += 1;
                blocked += usize::from(cache.try_lock().is_err());
                assert_eq!(path, key);
                vec!["build".into()]
            });
            assert_eq!(result.as_deref(), Some("build"));
        }
    }
    eprintln!("suggestions=200 scans={scans} scans_under_lock={blocked}");
    assert_eq!((scans, blocked), (2, 0));
}

thread_local! {
    pub static COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn find_reuses_long_key_on_hits() {
    if std::env::var_os("ASTER_TEST_LONG_KEY").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "executable_names::tests::find_reuses_long_key_on_hits","--nocapture"])
            .env("ASTER_TEST_LONG_KEY","1").env("PATH","p".repeat(8192)).env("PATHEXT",".EXE")
            .output().unwrap();
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success());
        return;
    }
    let (path, extensions) = environment();
    *INDEX.lock().unwrap() = Some(Arc::new(Index { path, extensions, refreshed: Instant::now(), names: vec!["build".into()] }));
    for _ in 0..100 { assert_eq!(find("buil").as_deref(), Some("build")); }
    eprintln!("MEASURE key copies={}", COPIED.get());
    assert_eq!(COPIED.get(), 0);
}
