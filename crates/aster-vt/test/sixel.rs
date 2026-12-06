use super::{decode as sixel, *};

fn decode(data: &[u8], transparent: bool) -> Option<Bitmap> { sixel(data, transparent, &AtomicBool::new(false)) }

#[test]
fn repeats_registers_transparency_and_multiple_bands() {
    let bitmap = decode(b"\"1;1;3;12#2;2;100;0;0!3@$#3;1;240;50;100A-#2B", true).unwrap();
    assert_eq!(bitmap.size, [3,12]);
    let at = |x: usize,y: usize| &bitmap.rgba[(y*3+x)*4..(y*3+x+1)*4];
    assert_eq!(at(2,0), [255,0,0,255]);
    assert_eq!(at(0,1), [0,255,0,255]);
    assert_eq!(at(2,1), [0;4]);
    assert_eq!(at(0,7), [255,0,0,255]);
    assert!(decode(b"!99999999~", false).is_none());
}

#[test]
fn opaque_gaps_use_register_zero_at_the_first_raster_column() {
    let image = decode(b"#0;2;0;100;0#1;2;100;0;0@#0;2;0;0;100?",false).unwrap();
    assert_eq!(&image.rgba[..8], &[255,0,0,255,0,255,0,255]);
    assert_eq!(&decode(b"#0;2;0;100;0?",true).unwrap().rgba[..4], &[0;4]);
}
