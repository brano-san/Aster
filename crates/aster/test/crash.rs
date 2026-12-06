use super::*;

#[test]
fn crash_loop_requires_two_distinct_recent_short_lived_starts() {
    let starts = [10 * SECOND, 100 * SECOND];
    let reports = [(70 * SECOND, starts[0], PathBuf::from("a")), (105 * SECOND, starts[1], PathBuf::from("b"))];
    let notice = decision(&starts, &reports);
    assert!(notice.offer_safe_mode);
    assert_eq!(notice.report, Some(PathBuf::from("b")));
    assert!(!decision(&starts, &reports[..1]).offer_safe_mode);
    assert!(!decision(&starts, &[(71 * SECOND, starts[0], "a".into()), reports[1].clone()]).offer_safe_mode);
    let later = [starts[0], starts[1], 120 * SECOND];
    assert!(decision(&later, &reports).report.is_none());
    assert!(!decision(&later, &reports).offer_safe_mode);
}

#[test]
fn panic_hook_writes_a_report_recovered_by_the_next_start() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp").join(format!("crash-test-{}-{}", std::process::id(), timestamp()));
    std::fs::create_dir_all(&dir).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash::tests::panic_report_child"])
        .env("ASTER_TEST_PANIC_REPORT_DIR", &dir).output().unwrap();
    assert!(!output.status.success());
    let notice = history(&dir).unwrap();
    let text = std::fs::read_to_string(notice.report.unwrap()).unwrap();
    for expected in ["fixture panic", "Thread:", "Extensions:", "Version:", "OS:", "test/crash.rs"] {
        assert!(text.replace('\\', "/").contains(expected), "{expected}");
    }
    assert!(!notice.offer_safe_mode);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn panic_report_child() {
    let Some(dir) = std::env::var_os("ASTER_TEST_PANIC_REPORT_DIR") else { return };
    begin(Path::new(&dir), |p| File::create_new(p)).unwrap();
    panic!("fixture panic");
}

#[test]
fn extension_startup_waits_for_an_explicit_recovery_decision() {
    let pending = ExtensionStartup::new(false, true);
    assert_eq!(pending, ExtensionStartup::AwaitingAnswer);
    assert_eq!(pending.answer(true), ExtensionStartup::SafeMode);
    assert_eq!(pending.answer(false), ExtensionStartup::Enabled);
    assert_eq!(ExtensionStartup::new(true, true).answer(false), ExtensionStartup::SafeMode);
}


#[test]
fn startup_keeps_twenty_newest_numeric_crash_reports() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp").join(format!("prune-{}-{}", std::process::id(), timestamp()));
    std::fs::create_dir_all(&dir).unwrap();
    for n in 1..=24 { File::create(dir.join(format!("crash-{n}.txt"))).unwrap(); }
    File::create(dir.join("crash-notes.txt")).unwrap();
    assert_eq!(history(&dir).unwrap().report, Some(dir.join("crash-24.txt")));
    for n in 1..=24 { assert_eq!(dir.join(format!("crash-{n}.txt")).exists(), n > 4); }
    assert!(dir.join("crash-notes.txt").exists());
    std::fs::remove_dir_all(dir).unwrap();
}
