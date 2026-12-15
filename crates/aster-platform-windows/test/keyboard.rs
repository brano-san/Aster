use super::*;

#[test]
fn first_layout_character_matches_lossy_utf16_decoding() {
    for units in [&[][..], &[65], &[0x0416, 0x0301], &[0xd83d, 0xde42, 0x42], &[0xd800], &[0xd800, 65], &[0xdc00]] {
        assert_eq!(first(units), String::from_utf16_lossy(units).chars().next());
    }
}

#[test]
fn repeated_key_and_release_keep_their_physical_position() {
    let repeat = details(0x41, (30 << 16) | (1 << 30), true);
    let release = details(0x41, (30 << 16) | (1 << 30), false);
    assert!(repeat.repeat);
    assert!(!release.repeat);
    assert_eq!(repeat.base, Some('a'));
    assert_eq!(release.base, repeat.base);
    assert!(release.text.is_empty());
}

#[test]
fn first_character_has_no_heap_allocations() {
    let inputs = [&[0x0416, 0x0301][..], &[0xd83d, 0xde42, 0x42], &[0xd800], &[]];
    let expected = inputs.map(|units| String::from_utf16_lossy(units).chars().next());
    let mut last = [None; 4];
    let counts = crate::allocations(|| {
        for _ in 0..5000 {
            for (i, units) in inputs.iter().enumerate() {
                last[i] = std::hint::black_box(first(std::hint::black_box(units)));
            }
        }
    });
    eprintln!("first calls=20000 allocation_counts={counts:?}");
    assert_eq!(last, expected);
    assert_eq!(counts, (0, 0, 0));
}
