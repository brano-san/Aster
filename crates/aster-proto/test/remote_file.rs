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

#[test]
fn reordered_entries_match_stable_keys_for_duplicate_names_and_cycles() {
    for len in [0, 1, 2, 3, 32, 257, 4096] {
        let names = ["й", "Й", "a", "A", "A", "d", "f", "Ġ", "İ", "i\u{307}", "🦀"];
        let mut entries: Vec<_> = (0..len).map(|i| FileEntry {
            name: names[(i * 37 + len) % names.len()].into(),
            dir: i % 3 == 0, link: i % 4 == 0, size: i as u64, mode: None, modified: None,
        }).collect();
        let mut expected = entries.clone();
        expected.sort_by_cached_key(FileEntry::name_key);
        sort_by_name(&mut entries);
        assert!(entries == expected);
    }
}
