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

#[test]
fn shutdown_waits_for_update_publication_or_rollback() {
    for rollback in [false, true] {
        let dir = unique(&std::env::temp_dir(), ".dir").unwrap();
        fs::create_dir(&dir).unwrap();
        let live = dir.join("a");
        fs::write(&live, b"before").unwrap();
        let publication = crate::update::Publication::default();
        let permit = publication.begin().unwrap();
        let lock = Installation::begin(&dir).unwrap();
        let mut entry = Entry::stage(&lock, live.clone(), b"after").unwrap();
        entry.publish(&lock).unwrap();
        let waiting = publication.close();
        let blocked = waiting.as_ref().is_some_and(|rx| rx.try_recv() == Err(crossbeam_channel::TryRecvError::Empty));
        if rollback {
            entry.rollback().unwrap();
        } else {
            let (backup, old) = entry.backup.as_ref().unwrap();
            fs::rename(backup, old).unwrap();
        }
        drop(entry);
        drop(lock);
        drop(permit);
        assert_eq!(fs::read(&live).unwrap(), if rollback { b"before".as_slice() } else { b"after" });
        drop(Installation::begin(&dir).unwrap());
        fs::remove_dir_all(dir).unwrap();
        assert!(blocked);
        assert!(waiting.unwrap().recv().is_err());
        assert!(publication.begin().is_none());
    }
}
