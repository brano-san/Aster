use super::*;

fn chunks(png: &[u8]) -> Vec<(String, Vec<u8>)> {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let mut out = Vec::new();
    let mut at = 8;
    while at < png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        let body = &png[at + 4..at + 8 + len];
        assert_eq!(u32::from_be_bytes(png[at + 8 + len..at + 12 + len].try_into().unwrap()), crc32fast::hash(body));
        out.push((String::from_utf8_lossy(&body[..4]).into_owned(), body[4..].to_vec()));
        at += 12 + len;
    }
    out
}

fn stored(z: &[u8]) -> Vec<u8> {
    let mut raw = Vec::new();
    let mut at = 2;
    loop {
        let last = z[at] & 1 == 1;
        let n = u16::from_le_bytes([z[at + 1], z[at + 2]]) as usize;
        assert_eq!(u16::from_le_bytes([z[at + 3], z[at + 4]]), !(n as u16));
        raw.extend_from_slice(&z[at + 5..at + 5 + n]);
        at += 5 + n;
        if last {
            assert_eq!(at + 4, z.len());
            return raw;
        }
    }
}

#[test]
fn png_round_trips_its_rows_and_a_zero_size_window_gives_one_black_pixel() {
    let raw = [0, 1, 2, 3, 0, 4, 5, 6];
    let c = chunks(&png(1, 2, &raw));
    assert_eq!(c.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["IHDR", "IDAT", "IEND"]);
    assert_eq!(&c[0].1[..8], &[0, 0, 0, 1, 0, 0, 0, 2]);
    assert_eq!(stored(&c[1].1), raw);
    for (w, h) in [(0, 0), (0, 5), (5, 0)] {
        let c = chunks(&png(w, h, &[]));
        assert_eq!(&c[0].1[..8], &[0, 0, 0, 1, 0, 0, 0, 1]);
        assert_eq!(stored(&c[1].1), [0, 0, 0, 0]);
    }
}

#[test]
fn failed_growth_preserves_capacity_and_retries() {
    let (mut capacity, mut storage) = (4, 4);
    assert!(grow(&mut capacity, &mut storage, 7, |_| Err(PlatformError::new(-1, "allocation failed"))).is_err());
    assert_eq!((capacity, storage), (4, 4));
    grow(&mut capacity, &mut storage, 7, Ok).unwrap();
    assert_eq!((capacity, storage), (8, 8));
}

#[test]
fn uploads_require_complete_pixels_inside_the_atlas() {
    let slot = Slot { x: 2, y: 1, w: 2, h: 3 };
    assert!(upload_box(4, slot, 24).is_some());
    assert!(upload_box(4, slot, 23).is_none());
    assert!(upload_box(4, Slot { x: u32::MAX, ..slot }, 24).is_none());
    assert!(upload_box(4, Slot { w: 0, ..slot }, 0).is_none());
}

#[test]
fn failed_resize_keeps_the_old_extent_and_retries() {
    let mut size = (80, 60);
    assert!(resize_to(&mut size, (90, 60), || Err(PlatformError::new(-1, "resize failed"))).is_err());
    assert_eq!(size, (80, 60));
    let mut retried = false;
    resize_to(&mut size, (90, 60), || { retried = true; Ok(()) }).unwrap();
    assert!(retried);
    assert_eq!(size, (90, 60));
}
