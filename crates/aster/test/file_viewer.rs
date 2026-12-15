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
        let mut encoder = png::Encoder::new(&mut bytes, 2048, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.write_header().unwrap().write_image_data(&[0; 2048 * 3]).unwrap();
    }
    let document = decode(Path::new("picture"), bytes).unwrap();
    let Document::Image(bitmap) = &*document else { panic!() };
    assert_eq!(bitmap.size, [2048, 1]);
    assert_eq!(decode(Path::new("bad.png"), b"\x89PNG\r\n\x1a\n".to_vec()).unwrap_err(), FileError::Image);
}

#[test]
fn large_viewer_rasters_fit_the_atlas_with_headers_and_a_neighbor() {
    let edge = crate::handler::ATLAS;
    let mut fitted = 0;
    for [width, height] in [[4096, 1], [4096, 4096], [5000, 2000]] {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, width, height);
            encoder.set_color(png::ColorType::Grayscale);
            let pixels = vec![0x90; (width * height) as usize];
            encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
        }
        let document = decode(Path::new("picture"), bytes).unwrap();
        let Document::Image(bitmap) = &*document else { panic!() };
        assert_eq!(bitmap.source_size, [width, height]);
        let mut atlas = aster_gfx::atlas::Atlas::new(edge);
        atlas.alloc(edge - 1, 64).unwrap();
        atlas.alloc(1024, 1024).unwrap();
        let [w, h] = bitmap.size;
        let slot = atlas.alloc(w, h);
        println!("{width}x{height} decoded={w}x{h} rgba_bytes={} allocated={}", bitmap.rgba.len(), slot.is_some());
        fitted += usize::from(slot.is_some());
    }
    assert_eq!(fitted, 3);
}
