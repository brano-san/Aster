use super::*;

#[test]
fn paste_transforms_preserve_unaffected_line_endings() {
    assert_eq!(Transform::Tabs.apply("a\tb"), "a    b");
    assert_eq!(Transform::Strip.apply("a\n\r\n"), "a\n");
    assert_eq!(Transform::Join.apply(" a\r\n\nb "), "a b");
    assert_eq!(Transform::Newlines.apply("a\rb\r\nc\nd"), "a\rb\nc\nd");
    assert_eq!(Transform::Trim.apply(" a \r\n b\t\rc "), "a\r\nb\rc");
}
