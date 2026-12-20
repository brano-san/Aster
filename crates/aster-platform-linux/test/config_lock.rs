use super::*;
use std::os::unix::fs::MetadataExt;

#[test]
fn config_lock_preserves_contents_and_reports_contention() {
    use std::hash::{BuildHasher, RandomState};
    let nonce = RandomState::new().hash_one(std::process::id());
    let path = std::env::temp_dir().join(format!("aster-lock-{nonce:016x}"));
    let file = lock(&path).unwrap();
    assert_eq!(file.metadata().unwrap().mode() & 0o077, 0);
    std::fs::write(&path, b"saved").unwrap();
    assert!(try_lock(&path).unwrap().is_none());
    file.unlock().unwrap();
    let next = try_lock(&path).unwrap().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"saved");
    drop(next);
    std::fs::remove_file(path).unwrap();
}
