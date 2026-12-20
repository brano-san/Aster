use super::*;

fn interrupted(root: &Path, destination: &Path) -> PathBuf {
    let pending = root.join(".aster-stage_1-2");
    let backup = root.join(format!("{PREFIX}1-3"));
    for dir in [destination, &pending, &backup] { fs::create_dir(dir).unwrap(); }
    for (dir, version) in [(destination, "1.0"), (&pending, "2.0")] {
        fs::write(dir.join(MANIFEST), format!("id='demo'\nname='Demo'\nversion='{version}'\ncommand='run'\n")).unwrap();
        fs::write(dir.join("run"), version).unwrap();
    }
    record(root, &backup, destination, &pending).unwrap();
    fs::rename(destination, backup.join("original")).unwrap();
    backup
}

#[test]
fn scan_recovers_interrupted_extension_replace() {
    let root = crate::update_files::unique(&std::env::temp_dir(), ".extensions").unwrap();
    fs::create_dir(&root).unwrap();
    let destination = root.join("custom folder");
    let backup = interrupted(&root, &destination);
    for _ in 0..2 {
        let registry = super::super::scan(&root, &[]);
        assert!(registry.errors.is_empty());
        assert_eq!(registry.entries.len(), 1);
        assert_eq!(registry.entries[0].directory, destination);
        assert_eq!(registry.entries[0].manifest.version, "1.0");
        assert_eq!(fs::read(destination.join("run")).unwrap(), b"1.0");
    }
    assert!(!backup.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn extension_recovery_leaves_occupied_or_unverified_backups_alone() {
    for occupied in [true, false] {
        let root = crate::update_files::unique(&std::env::temp_dir(), ".extensions").unwrap();
        fs::create_dir(&root).unwrap();
        let destination = root.join("demo");
        let backup = interrupted(&root, &destination);
        if occupied { fs::create_dir(&destination).unwrap(); }
        else { fs::write(backup.join(RECORD), "{}").unwrap(); }
        let registry = super::super::scan(&root, &[]);
        assert!(registry.errors.iter().any(|error| error.directory == backup));
        assert!(registry.entries.is_empty());
        assert!(backup.join("original").exists());
        assert_eq!(destination.exists(), occupied);
        fs::remove_dir_all(root).unwrap();
    }
}
