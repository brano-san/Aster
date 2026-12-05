use super::*;
use std::io::Cursor;

#[test]
fn lossless_jpeg_gray_samples_use_the_frame_precision() {
    let headers = [0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xC3, 0, 3, 12];
    let precision = jpeg_precision(&mut Cursor::new(headers)).unwrap();
    assert_eq!(precision, 12);
    assert_eq!(Pixels::Gray16(precision).rgba(&4095_u16.to_ne_bytes()), [255; 4]);
    assert_eq!(Pixels::Gray16(precision).rgba(&2048_u16.to_ne_bytes()), [128, 128, 128, 255]);
}
