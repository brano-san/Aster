use super::*;

#[test]
fn staging_and_backup_names_stay_in_the_target_directory() {
    assert_eq!(sibling("/srv/config", "upload", 0xabc), "/srv/.config.aster-upload-00000abc");
    assert_eq!(sibling("/x", "backup", 0x1234abcd), "/.x.aster-backup-1234abcd");
    assert_eq!(sibling("x", "upload", 0), ".x.aster-upload-00000000");
}
