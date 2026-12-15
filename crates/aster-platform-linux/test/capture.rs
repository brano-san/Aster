use super::*;

#[test]
fn published_capture_preserves_display_order() {
    let path = std::env::temp_dir().join(format!("aster-image-{}.png", std::process::id()));
    publish(&path, Frame { width: 1, height: 2, pixels: vec![4, 5, 6, 255, 1, 2, 3, 0] }).unwrap();
    assert_eq!(&std::fs::read(&path).unwrap()[48..56], &[0, 1, 2, 3, 0, 4, 5, 6]);
    std::fs::remove_file(path).unwrap();
}
