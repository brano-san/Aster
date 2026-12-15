use super::*;

#[test]
fn reservations_cover_descendants_in_both_directions() {
    let registry = Registry::default();
    let file = registry.reserve("/tree/a", false).unwrap();
    assert!(registry.reserve("/tree", true).is_err());
    drop(file);
    let tree = registry.reserve("/tree", true).unwrap();
    assert!(matches!(registry.reserve("/tree/a", false), Err(true)));
    assert!(registry.reserve("/", true).is_err());
    assert!(registry.reserve("/tree2", true).is_ok());
    drop(tree);
    assert_eq!(key(".././a/../../b"), "../../b");
    assert_eq!(key("/a/b/../../../c"), "/c");
}

#[test]
fn deep_keys_share_one_buffer() {
    let path = "/x".repeat(4_194_304);
    let registry = Registry::default();
    let file = registry.reserve(&path, false).unwrap();
    assert_eq!(file.path.capacity(), path.len());
    assert_eq!(Arc::strong_count(&file.path), 2);
    assert_eq!(file.path.as_str(), path);
    println!("old_refs={} new_key={}", path.len() / 2 * std::mem::size_of::<&str>(), file.path.capacity());
    let other = registry.reserve("/collision", false).unwrap();
    for _ in 0..64 { assert!(registry.reserve("/collision", false).is_err()); }
    drop(other);
    assert_eq!(registry.active.lock().unwrap().len(), 1);
}
