use super::*;

#[test]
fn color_and_titles_are_stripped_across_reads_and_crlf_is_one_break() {
    let mut text = PlainText::default();
    let mut out = Vec::new();
    for piece in [b"\x1b[32".as_slice(), b"mbuild ", b"\x1b]2;title\x1b", b"\\ok\x1b[0m\r", b"\nnext\rline"] {
        text.feed(piece, &mut out);
    }
    assert_eq!(out, b"build ok\nnext\nline");
}
