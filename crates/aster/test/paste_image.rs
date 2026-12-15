use super::*;

fn dib(header: usize, width: i32, height: i32, bpp: u32, compression: u32) -> Vec<u8> {
    let mut bytes = vec![0; header];
    for (offset, value) in [(0, header as u32), (4, width as u32), (8, height as u32), (12, bpp << 16 | 1), (16, compression)] {
        bytes[offset..offset+4].copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

#[test]
fn dib_rows_obey_orientation_padding_and_opaque_rgb() {
    let mut bytes = dib(40, 1, 2, 24, 0);
    bytes.extend([255,0,0,0, 0,0,255,0]);
    assert_eq!(dib_rgba(&bytes).unwrap(), (1, 2, vec![255,0,0,255, 0,0,255,255]));
    validate_png(&png_from_dib(&bytes).unwrap()).unwrap();
    let mut bytes = dib(40, 1, -2, 32, 0);
    bytes.extend([255,0,0,0, 0,0,255,17]);
    assert_eq!(dib_rgba(&bytes).unwrap().2, [0,0,255,255, 255,0,0,255]);
    assert!(dib_rgba(&bytes[..43]).is_err());
    assert!(dib_rgba(&dib(40, i32::MAX, i32::MIN, 32, 0)).is_err());
}

#[test]
fn dib_bitfields_use_external_masks_or_embedded_color_and_alpha_masks() {
    let masks = [0x3ffu32, 0xffc00, 0x3ff00000, 0xc0000000];
    for header in [40, 124] {
        let mut bytes = dib(header, 1, 1, 32, 3);
        if header == 40 { bytes.resize(52, 0); }
        for (i, mask) in masks[..if header == 40 { 3 } else { 4 }].iter().enumerate() { bytes[40+i*4..44+i*4].copy_from_slice(&mask.to_le_bytes()); }
        bytes.extend((0x80000000u32 | 512 << 10 | 1023).to_le_bytes());
        assert_eq!(dib_rgba(&bytes).unwrap().2, [255,128,0,if header == 40 { 255 } else { 170 }]);
    }
}

#[test]
fn image_names_reserve_exclusively_and_cleanup_only_aged_generated_names() {
    let time = UNIX_EPOCH + Duration::from_secs(123);
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("aster-image-test-{}-{nonce}", std::process::id()));
    let (a, first) = reserve(&dir, time).unwrap();
    let (b, second) = reserve(&dir, time).unwrap();
    drop((first, second));
    assert_ne!(a, b);
    assert_eq!(a.file_name().unwrap(), "aster-paste-123000000000.png");
    assert!(!expired("aster-paste-123.png", time, time + Duration::from_secs(86400)));
    assert!(expired("aster-paste-123.png", time, time + Duration::from_secs(86401)));
    assert!(!expired("other.png", time, time + Duration::from_secs(86401)));
    fs::remove_file(a).unwrap();
    fs::remove_file(b).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn image_backlog_does_not_delay_text_or_grow_without_limit() {
    let (release, gate) = crossbeam_channel::bounded(1);
    let worker = Worker::start(move || gate.recv().unwrap()).unwrap();
    let (done, first) = crossbeam_channel::bounded(1);
    worker.submit(Ok(ClipboardData::Png(Vec::new())), move |result| done.send(result.is_err()).unwrap());
    assert!(first.try_recv().is_err());
    let (done, responses) = crossbeam_channel::unbounded();
    let text = done.clone();
    worker.submit(Ok(ClipboardData::Text("next".into())), move |result| {
        text.send(matches!(result, Ok(Content::Text(value)) if value == "next")).unwrap();
    });
    worker.submit(Ok(ClipboardData::Dib(Vec::new())), move |result| {
        done.send(matches!(result, Err(error) if error.kind() == io::ErrorKind::ResourceBusy)).unwrap();
    });
    assert!(responses.try_recv().unwrap());
    assert!(responses.try_recv().unwrap());
    release.send(()).unwrap();
    assert!(first.recv_timeout(Duration::from_secs(5)).unwrap());
}
