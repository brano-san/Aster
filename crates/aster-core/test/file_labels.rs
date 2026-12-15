use super::*;

#[test]
fn visible_attributes_follow_reordering_language_and_shrinking_lists() {
    crate::i18n::set_language("en");
    let file = FileEntry { name: "x".into(), dir: false, link: false, size: 2, mode: Some(0o644), modified: Some(951_782_400) };
    let dir = FileEntry { dir: true, mode: None, modified: None, ..file.clone() };
    let mut labels = Labels::default();
    let first = labels.row(0, &file);
    assert_eq!(first, &[Some("rw-r--r--".into()), Some("2 B".into()), Some("2000-02-29".into())]);
    let ptr = first[0].as_ref().unwrap().as_ptr();
    assert_eq!(labels.row(0, &file)[0].as_ref().unwrap().as_ptr(), ptr);
    assert_eq!(labels.row(1, &dir), &[None, None, None]);
    assert_eq!(labels.row(0, &dir), &[None, None, None]);
    assert_eq!(labels.row(1, &file)[1].as_deref(), Some("2 B"));
    crate::i18n::set_language("ru");
    assert_eq!(labels.row(1, &file)[2].as_deref(), Some("29.02.2000"));
    assert_eq!(crate::sync::conflict_name("x", 4_107_542_400), "x (conflict 2100-03-01)");
    assert_eq!(crate::sync::date(0), "1970-01-01");
    crate::i18n::set_language("en");
    labels.truncate(1);
    assert_eq!(labels.0.len(), 1);
    labels.truncate(0);
    assert!(labels.0.is_empty());
}
