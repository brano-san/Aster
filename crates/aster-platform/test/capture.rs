use super::*;

#[test]
fn bottom_up_pixels_are_saved_in_display_order_without_alpha() {
    let png = bottom_up_rgba(1, 2, &[4, 5, 6, 255, 1, 2, 3, 0]);
    assert_eq!(&png[48..56], &[0, 1, 2, 3, 0, 4, 5, 6]);
    assert!(png.ends_with(b"IEND\xaeB\x60\x82"));
    assert_eq!(bottom_up_rgba(0, 0, &[]), bottom_up_rgba(1, 1, &[0; 4]));
    assert_eq!(bottom_up_rgba(0, u32::MAX, &[]), bottom_up_rgba(1, 1, &[0; 4]));
    assert!(bottom_up_rgba(2, 3, &[0; 4]).is_empty());
}
