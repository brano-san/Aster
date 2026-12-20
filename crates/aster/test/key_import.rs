use super::*;

#[test]
fn import_checks_the_actual_size_and_file_type() {
    let flag = AtomicBool::new(false);
    assert!(read_limited(std::io::repeat(b'a').take(KEY_LIMIT), &flag).is_some());
    assert!(read_limited(std::io::repeat(b'a'), &flag).is_none());
    assert!(read_limited(&b"  "[..], &flag).is_none());
    assert!(read_key(Path::new(env!("CARGO_MANIFEST_DIR")), &flag).is_none());
}
