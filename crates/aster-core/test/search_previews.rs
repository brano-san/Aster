use super::*;

#[test]
fn masked_search_scans_wrapped_snapshot_once() {
    let mut vt = Terminal::new(aster_vt::Size::new(80, 8), Default::default(), Arc::new(|_| {}));
    vt.feed(&[b'x'; 80000]);
    let coordinates = vt.history_coordinates();
    let mut regex = aster_vt::search::compile("x", Default::default()).unwrap();
    let pattern = Arc::new(Patterns::compile(&["x+".into()]).0);
    let mut cache = Cache::default();
    SCANNED.set(0);
    for row in (0..5).map(|i| 7 - i * 204) {
        let mut hits = vt.buffer_matches(&mut regex, row, row, 1, None);
        assert_eq!(hits.len(), 1);
        let batch = cache.capture(&vt, coordinates, &hits, || false).unwrap();
        apply(batch, &pattern, &mut hits, None, || false).unwrap();
        assert_eq!(hits[0].preview.as_ref().unwrap().text, "•".repeat(80));
    }
    assert_eq!(SCANNED.get(), 80000);
}

#[test]
fn preview_mask_cancellation_and_pattern_change_never_publish_stale_bits() {
    let line = "x".repeat(132);
    let patterns = Arc::new(Patterns::compile(&["x+".into()]).0);
    assert!(PreviewMask::new(&line, &patterns, None, || true).is_none());
    let plain = Arc::new(Patterns::compile(&[]).0);
    let mut vt = Terminal::new(aster_vt::Size::new(66, 2), Default::default(), Arc::new(|_| {}));
    vt.feed(line.as_bytes());
    let coordinates = vt.history_coordinates();
    let mut cache = Cache::default();
    let mut regex = aster_vt::search::compile("x", Default::default()).unwrap();
    for (rules, expected) in [(&plain, 'x'), (&patterns, '•')] {
        let mut hits = vt.buffer_matches(&mut regex, 1, 1, 1, None);
        let batch = cache.capture(&vt, coordinates, &hits, || false).unwrap();
        apply(batch, rules, &mut hits, None, || false).unwrap();
        assert_eq!(hits[0].preview.as_ref().unwrap().text, expected.to_string().repeat(66));
    }
}
