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

#[test]
fn owned_frame_preserves_rgba_storage_and_checks_length_and_cancellation() {
    let cancel = AtomicBool::new(false);
    let data = vec![255,0,127,128,100,255,255,0];
    let ptr = data.as_ptr();
    let image = raw([2,1],data,true,&cancel).unwrap();
    assert_eq!(image.rgba,[128,0,64,128,0,0,0,0]);
    assert_eq!(image.rgba.as_ptr(),ptr);
    let mut padded = Vec::with_capacity(4096);
    padded.extend_from_slice(&[50,40,30,255]);
    assert_eq!(raw([1,1],padded,true,&cancel).unwrap().rgba.capacity(),4);
    assert!(raw([1,1],vec![0;3],true,&cancel).is_err());
    cancel.store(true,Ordering::Release);
    assert!(raw([1,1],vec![0;4],true,&cancel).is_err());
}
