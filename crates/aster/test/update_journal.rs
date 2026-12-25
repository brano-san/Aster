use super::super::{Entry, Installation, unique};
use super::*;

fn setup() -> (PathBuf, Vec<PathBuf>) {
    let dir = unique(&std::env::temp_dir(), ".dir").unwrap();
    fs::create_dir(&dir).unwrap();
    let targets = vec![dir.join("a"), dir.join("b")];
    for live in &targets { fs::write(live, b"old").unwrap(); }
    (dir, targets)
}

#[test]
fn interrupted_publication_restores_previous_set_before_next_install() {
    for changed in [false, true] {
        let (dir, targets) = setup();
        let mut lock = Installation::begin(&dir, &targets).unwrap();
        let mut entries: Vec<_> = targets.iter().map(|live| Entry::stage(&lock, live.clone(), b"new").unwrap()).collect();
        prepare(&lock.work, &entries).unwrap();
        entries[0].publish(&lock).unwrap();
        fs::rename(&targets[1], entries[1].staged.with_extension("backup")).unwrap();
        drop(entries);
        lock.interrupted = true;
        drop(lock);
        if changed {
            fs::write(&targets[0], b"changed").unwrap();
            assert!(Installation::begin(&dir, &targets).is_err());
            assert_eq!(fs::read(&targets[0]).unwrap(), b"changed");
            assert!(!targets[1].exists());
            assert!(dir.join(".aster-update").exists());
        } else {
            drop(Installation::begin(&dir, &targets).unwrap());
            for live in &targets { assert_eq!(fs::read(live).unwrap(), b"old"); }
            assert!(!dir.join(".aster-update").exists());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn verified_completion_and_interrupted_staging_release_only_the_marker() {
    for published in [true, false] {
        let (dir, targets) = setup();
        let mut lock = Installation::begin(&dir, &targets).unwrap();
        let mut entries: Vec<_> = targets.iter().map(|live| Entry::stage(&lock, live.clone(), b"new").unwrap()).collect();
        if published {
            prepare(&lock.work, &entries).unwrap();
            for entry in &mut entries { entry.publish(&lock).unwrap(); }
            complete(&lock.work).unwrap();
        }
        let backup = entries[0].staged.with_extension("backup");
        drop(entries);
        lock.interrupted = true;
        drop(lock);
        drop(Installation::begin(&dir, &targets).unwrap());
        for live in &targets { assert_eq!(fs::read(live).unwrap(), if published { b"new" } else { b"old" }); }
        if published { assert_eq!(fs::read(backup).unwrap(), b"old"); }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn unknown_update_markers_never_authorize_recovery() {
    let (dir, targets) = setup();
    let marker = dir.join(".aster-update");
    fs::write(&marker, "../outside.update").unwrap();
    assert!(Installation::begin(&dir, &targets).is_err());
    assert_eq!(fs::read(&marker).unwrap(), b"../outside.update");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn interruption_while_writing_the_plan_does_not_block_later_updates() {
    for (leftover, recovered) in [("publishing-v1.1.2.3.tmp", true), ("publishing-v1.tmp", false), ("publishing-v1.1.2.x.tmp", false), ("other.1.2.3.tmp", false)] {
        let (dir, targets) = setup();
        let mut lock = Installation::begin(&dir, &targets).unwrap();
        let entries: Vec<_> = targets.iter().map(|live| Entry::stage(&lock, live.clone(), b"new").unwrap()).collect();
        fs::write(lock.work.join(leftover), b"[").unwrap();
        drop(entries);
        lock.interrupted = true;
        drop(lock);
        assert_eq!(Installation::begin(&dir, &targets).is_ok(), recovered, "{leftover}");
        fs::remove_dir_all(dir).unwrap();
    }
}
