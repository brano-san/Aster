use super::*;

#[test]
fn name_order_groups_directories_and_preserves_exact_ties() {
    let mut entries = [
        ("я", false), ("a", true), ("Я", false), ("A", false),
        ("A", true), ("я", false), ("a", false), ("я", true),
    ].into_iter().enumerate().map(|(i, (name, dir))| FileEntry {
        name: name.into(), dir, link: i == 0, size: i as u64, modified: Some(i as u64), mode: Some(0o644),
    }).collect::<Vec<_>>();
    let original = entries.clone();
    sort_by_name(&mut entries);
    let expected = [4, 1, 7, 3, 6, 2, 0, 5].map(|i| original[i].clone());
    assert_eq!(entries, expected);
    sort_by_name(&mut entries);
    assert_eq!(entries, expected);
    sort_by_name(&mut []);
}
