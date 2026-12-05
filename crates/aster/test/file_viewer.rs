use super::*;

#[test]
fn text_view_replaces_invalid_utf8_and_rejects_oversized_input() {
    let path = Path::new("notes.txt");
    assert_eq!(*decode(path, b"a\xff\nb".to_vec()).unwrap(), Document::from_text("a�\nb".into(), false));
    assert!(decode(path, vec![b'a'; TEXT_LIMIT + 1]).is_err());
}

#[test]
fn preview_accepts_latin1_and_rejects_binary_or_oversized_text() {
    let path = Path::new("notes.txt");
    assert_eq!(*preview(path, b"caf\xe9".to_vec()).unwrap(), Document::from_text("café".into(), false));
    assert!(preview(path, b"a\0b".to_vec()).is_err());
    assert!(preview(path, vec![b' '; (256 << 10) + 1]).is_err());
}

#[test]
fn viewer_decodes_png_by_content() {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.write_header().unwrap().write_image_data(&[0, 0, 0, 255, 0, 0]).unwrap();
    }
    let document = decode(Path::new("picture"), bytes).unwrap();
    let Document::Image(bitmap) = &*document else { panic!() };
    assert_eq!(bitmap.source_size, [2, 1]);
}
