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
