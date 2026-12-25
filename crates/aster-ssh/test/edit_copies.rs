use super::*;
use crate::test_server::temp_ssh_dir;

fn copy(root: &Path, id: &str) -> PathBuf {
    let folder = root.join(id);
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("notes.txt"), "text").unwrap();
    folder
}

#[test]
fn only_old_copies_are_removed_and_never_during_an_edit() {
    let root = temp_ssh_dir().join("edits");
    remove_old(&root, SystemTime::now()).unwrap();
    assert!(!root.exists());
    let editing = hold(&root).unwrap();
    let old = copy(&root, "1");
    let nested = copy(&root, "2");
    fs::create_dir(nested.join("folder")).unwrap();
    let other = copy(&root, "other");
    let later = SystemTime::now() + KEEP + Duration::from_secs(60);
    remove_old(&root, later).unwrap();
    assert!(old.exists());
    let second = hold(&root).unwrap();
    drop(editing);
    remove_old(&root, later).unwrap();
    assert!(old.exists());
    drop(second);
    remove_old(&root, SystemTime::now() + KEEP - Duration::from_secs(60)).unwrap();
    assert!(old.exists());
    let saved = copy(&root, "3");
    File::options().write(true).open(saved.join("notes.txt")).unwrap().set_modified(SystemTime::now() + Duration::from_secs(3600)).unwrap();
    remove_old(&root, later).unwrap();
    assert!(!old.exists());
    assert!(saved.exists() && nested.exists() && other.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn a_directory_open_to_others_or_reached_through_a_link_is_refused() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    let base = temp_ssh_dir();
    let root = base.join("edits");
    private_directory(&root).unwrap();
    private_directory(&root).unwrap();
    assert_eq!(root.metadata().unwrap().mode() & 0o777, 0o700);
    let link = base.join("link");
    symlink(&root, &link).unwrap();
    assert_eq!(hold(&link).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(hold(&root).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(remove_old(&root, SystemTime::now()).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert!(directory().to_str().unwrap().ends_with(&format!("aster-edit-{}", user().unwrap())));
}
