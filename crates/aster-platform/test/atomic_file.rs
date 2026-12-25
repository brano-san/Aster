use super::*;

#[test]
fn cleanup_removes_only_its_own_old_temporary_files() {
    let dir = std::env::temp_dir().join(format!("aster-stale-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let old = ["session.12.345.0.tmp", "config.1.2.3.tmp"];
    let foreign = ["session.json", "session.1.2.tmp", "session.1.2.3.4.tmp", "session.1.2.x.tmp", "session..2.3.tmp", "session.1.2.3.tmp.bak", "other.1.2.3.tmp", "mysession.1.2.3.tmp"];
    for name in old.iter().chain(&foreign) { fs::write(dir.join(name), b"text").unwrap(); }
    fs::create_dir(dir.join("session.7.8.9.tmp")).unwrap();
    let now = SystemTime::now();
    remove_stale(&dir, &["session", "config"], now + STALE_AFTER / 2).unwrap();
    remove_stale(&dir, &["session", "config"], now - STALE_AFTER * 2).unwrap();
    for name in old { assert!(dir.join(name).exists(), "{name}"); }
    remove_stale(&dir, &["session", "config"], now + STALE_AFTER * 2).unwrap();
    for name in old { assert!(!dir.join(name).exists(), "{name}"); }
    for name in foreign.iter().chain(&["session.7.8.9.tmp"]) { assert!(dir.join(name).exists(), "{name}"); }
    fs::remove_dir_all(dir).unwrap();
}
