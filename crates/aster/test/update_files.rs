use super::*;

#[test]
fn changed_publication_keeps_recovery_copy_outside_cleanup_slots() {
    let dir = unique(&std::env::temp_dir(), ".dir").unwrap();
    fs::create_dir(&dir).unwrap();
    let live = dir.join("a");
    fs::write(&live, b"before").unwrap();
    let lock = Installation::begin(&dir).unwrap();
    let mut entry = Entry::stage(&lock, live.clone(), b"after").unwrap();
    entry.publish(&lock).unwrap();
    #[cfg(windows)]
    entry.handle.take();
    fs::write(&live, b"other").unwrap();
    assert!(entry.rollback().is_err());
    let saved = entry.backup.as_ref().unwrap().0.clone();
    drop(entry);
    drop(lock);
    crate::update::remove_old(&live);
    assert_eq!(fs::read(&saved).unwrap(), b"before");
    assert_eq!(fs::read(&live).unwrap(), b"other");
    fs::remove_dir_all(dir).unwrap();
}
