use super::*;

#[test]
fn temporary_transfers_require_a_descendant_with_the_protocol_marker() {
    let root = std::env::temp_dir();
    assert!(temporary(&root.join("tty-graphics-protocol-42").join("frame"), &root));
    assert!(!temporary(&root.join("other-file"), &root));
    assert!(!temporary(&root.join("..").join("tty-graphics-protocol-other"), &root));
    assert!(!temporary(&root.with_extension("other").join("tty-graphics-protocol-42"), &root));
}
