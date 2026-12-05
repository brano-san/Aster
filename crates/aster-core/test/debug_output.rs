use super::*;

#[test]
fn escaped_output_round_trips_every_byte_and_literal_escape_looking_text() {
    let mut bytes: Vec<_> = (0..=255).collect();
    bytes.extend_from_slice(br"\x1b\r\n\\");
    assert_eq!(unescape(&escape(&bytes)).unwrap(), bytes);
    assert_eq!(escape(b"\x1b\r\nabc"), "\\x1b\\r\\nabc");
    for invalid in ["\\", "\\x", "\\x0g", "\\t", "λ"] {
        assert_eq!(unescape(invalid), None);
    }
}
