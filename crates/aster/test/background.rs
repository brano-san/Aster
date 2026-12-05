use super::*;
use std::io::Cursor;

#[test]
fn png_background_decodes_premultiplied_pixels() {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[200, 20, 0, 128, 7, 8, 9, 255]).unwrap();
    }
    let bitmap = decode(Cursor::new(bytes)).unwrap();
    assert_eq!(bitmap.size, [2, 1]);
    assert_eq!(bitmap.source_size, [2, 1]);
    assert_eq!(bitmap.rgba, [100, 10, 0, 128, 7, 8, 9, 255]);
}
