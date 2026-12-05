use super::*;

#[test]
fn decisions_bind_the_version_and_permission_set_and_revocation_survives_reload() {
    let data = std::env::temp_dir().join(format!("aster-grants-{}", std::process::id()));
    let root = data.join("extensions");
    let root = Some(root.as_path());
    let mut m = Manifest::parse("id='sample'\nversion='1'\nname='Sample'").unwrap();
    assert_eq!(status(root, &m), None);
    assert!(!m.requested().contains(&aster_ext::Permission::PaneOutput));
    m.permissions = Some([aster_ext::Permission::PaneOutput].into_iter().collect());
    assert_eq!(status(root, &m), Some(Status::NeedsPermission));
    save(root, &(&m).into(), true).unwrap();
    assert_eq!(status(root, &m), None);
    m.permissions.as_mut().unwrap().insert(aster_ext::Permission::PaneWrite);
    assert_eq!(status(root, &m), Some(Status::NeedsPermission));
    save(root, &(&m).into(), false).unwrap();
    assert_eq!(status(root, &m), Some(Status::Revoked));
    m.version = "2".into();
    assert_eq!(status(root, &m), Some(Status::NeedsPermission));
    fs::remove_dir_all(data).unwrap();
}
