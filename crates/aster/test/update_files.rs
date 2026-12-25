use super::*;

#[test]
fn completed_swap_with_retained_backup_allows_next_update() {
    let dir = unique(&std::env::temp_dir(), ".dir").unwrap();
    fs::create_dir(&dir).unwrap();
    let live = dir.join("a");
    fs::write(&live, b"before").unwrap();
    let saved = std::cell::OnceCell::new();
    swap_with(&dir, &[("a".into(), b"first".to_vec())], |backup, _| {
        saved.set(backup.to_owned()).unwrap();
        Err(io::ErrorKind::WouldBlock.into())
    }).unwrap();
    swap(&dir, &[("a".into(), b"second".to_vec())]).unwrap();
    assert_eq!(fs::read(saved.get().unwrap()).unwrap(), b"before");
    assert_eq!(fs::read(&live).unwrap(), b"second");
    for slot in 0..=crate::update::OLD_SLOTS { fs::write(crate::update::old_name(&live, slot), "held").unwrap(); }
    swap(&dir, &[("a".into(), b"third".to_vec())]).unwrap();
    assert_eq!(fs::read(&live).unwrap(), b"third");
    assert_eq!(fs::read(crate::update::old_name(&live, 0)).unwrap(), b"held");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn installation_excludes_current_and_previous_owners() {
    let dir = unique(&std::env::temp_dir(), ".dir").unwrap();
    fs::create_dir(&dir).unwrap();
    let owner = Installation::begin(&dir, &[]).unwrap();
    assert!(Installation::begin(&dir, &[]).is_err());
    assert!(fs::create_dir(dir.join(".aster-update")).is_err());
    drop(owner);
    drop(Installation::begin(&dir, &[]).unwrap());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_finished_installation_frees_its_lock_while_a_child_still_holds_the_file() {
    let dir = crate::test_dir::TestDir::new("inherited-lock");
    let owner = Installation::begin(&dir, &[]).unwrap();
    let _inherited = owner.owner.try_clone().unwrap();
    drop(owner);
    drop(Installation::begin(&dir, &[]).unwrap());
}

#[test]
fn changed_publication_keeps_recovery_copy_outside_cleanup_slots() {
    let dir = unique(&std::env::temp_dir(), ".dir").unwrap();
    fs::create_dir(&dir).unwrap();
    let live = dir.join("a");
    fs::write(&live, b"before").unwrap();
    let lock = Installation::begin(&dir, &[]).unwrap();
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
fn a_program_replaced_while_it_is_published_is_not_accepted() {
    let dir = crate::test_dir::TestDir::new("replaced-update");
    let live = dir.join("a");
    fs::write(&live, b"before").unwrap();
    let lock = Installation::begin(&dir, &[]).unwrap();
    let mut entry = Entry::stage(&lock, live.clone(), b"after").unwrap();
    assert!(entry.publish_with(&lock, |_, live| fs::write(live, b"other")).is_err());
    assert!(entry.rollback().is_err());
    assert_eq!(fs::read(&entry.backup.as_ref().unwrap().0).unwrap(), b"before");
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
        let lock = Installation::begin(&dir, &[]).unwrap();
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
        drop(Installation::begin(&dir, &[]).unwrap());
        fs::remove_dir_all(dir).unwrap();
        assert!(blocked);
        assert!(waiting.unwrap().recv().is_err());
        assert!(publication.begin().is_none());
    }
}

#[test]
fn update_waits_for_the_startup_cleanup_of_another_process() {
    let dir = crate::test_dir::TestDir::new("busy-update");
    fs::write(dir.join("a"), b"before").unwrap();
    let owner = Installation::begin(&dir, &[]).unwrap();
    let cleanup = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(owner);
    });
    swap(&dir, &[("a".into(), b"after".to_vec())]).unwrap();
    cleanup.join().unwrap();
    assert_eq!(fs::read(dir.join("a")).unwrap(), b"after");
}

#[test]
fn update_reports_a_lock_that_stays_busy() {
    let dir = crate::test_dir::TestDir::new("held-update");
    let _owner = Installation::begin(&dir, &[]).unwrap();
    let mut pauses = 0;
    let result = wait_free(|| Installation::begin(&dir, &[]), |_| pauses += 1);
    assert_eq!(result.err().unwrap().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(pauses, 40);
}

fn age(path: &Path, days: u64) {
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.write(true).custom_flags(0x0200_0000);
    }
    #[cfg(unix)]
    options.read(true);
    let time = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400 + 60);
    options.open(path).unwrap().set_modified(time).unwrap();
}

#[test]
fn startup_removes_only_old_update_folders_without_saved_programs() {
    let dir = crate::test_dir::TestDir::new("abandoned");
    let live = dir.join("a");
    fs::write(&live, b"program").unwrap();
    let id = |n: u32| format!("aster-{n:032x}");
    let folder = |name: String, files: &[String], days| {
        let path = dir.join(name);
        fs::create_dir(&path).unwrap();
        for file in files { fs::write(path.join(file), b"x").unwrap(); }
        if days != 0 { age(&path, days); }
        path
    };
    let unpublished = ["operation".to_owned(), id(9) + ".new", "publishing-v1.1.2.3.tmp".to_owned(), "complete-v1.json".to_owned()];
    let gone = [folder(id(1) + ".update", &[], 1), folder(id(2) + ".update", &unpublished, 1)];
    let kept = [
        folder(id(3) + ".update", &unpublished, 0),
        folder(id(4) + ".update", &["operation".to_owned(), id(9) + ".backup"], 9),
        folder(id(5) + ".update", &[id(9) + ".retained"], 9),
        folder(id(6) + ".update", &["notes.txt".to_owned()], 9),
        folder("aster-1.update".into(), &[], 9),
        folder(id(7) + ".updates", &[], 9),
    ];
    crate::update::remove_old(&live);
    for path in gone { assert!(!path.exists(), "{}", path.display()); }
    for path in kept { assert!(path.exists(), "{}", path.display()); }
    assert!(live.exists());
}
