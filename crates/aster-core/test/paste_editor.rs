use super::*;

#[test]
fn short_lines_join_without_per_line_storage() {
    let input = "\u{2003}a \r \n\tб\r\n c \r".repeat(4096);
    assert_eq!(Transform::Join.apply(&input), "a б c ".repeat(4096).trim_end());
    assert_eq!(Transform::Trim.apply(&input), "a\r\nб\r\nc\r".repeat(4096));
    assert!(Transform::Join.apply(" \n\u{2003}\r").is_empty());
}

#[test]
fn paste_transforms_preserve_unaffected_line_endings() {
    assert_eq!(Transform::Tabs.apply("a\tb"), "a    b");
    assert_eq!(Transform::Strip.apply("a\n\r\n"), "a\n");
    assert_eq!(Transform::Join.apply(" a\r\n\nb "), "a b");
    assert_eq!(Transform::Newlines.apply("a\rb\r\nc\nd"), "a\rb\nc\nd");
    assert_eq!(Transform::Trim.apply(" a \r\n b\t\rc "), "a\r\nb\rc");
}
