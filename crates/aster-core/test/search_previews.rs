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

#[test]
fn preview_pages_release_between_reads_and_discard_changed_width() {
    let mut vt = Terminal::new(aster_vt::Size::new(80, 8), aster_vt::Options { scrollback: 26_000, ..Default::default() }, Arc::new(|_| {}));
    vt.feed(&vec![b'x'; 25_000 * 80]);
    let coordinates = vt.history_coordinates();
    let version = vt.buffer_version();
    let mut regex = aster_vt::search::compile("x", Default::default()).unwrap();
    let hits = vt.buffer_matches(&mut regex, 7, 7, 1, None);
    let shared = Arc::new(aster_vt::FairMutex::new(vt));
    for resize in [false, true] {
        let calls = std::cell::Cell::new(0);
        let cancel = || {
            let mut guard = shared.try_lock_unfair().unwrap();
            calls.set(calls.get() + 1);
            if resize && calls.get() == 205 { guard.resize(aster_vt::Size::new(81, 8)); }
            !resize && calls.get() == 205
        };
        let reader = Reader::new(&shared, version, &cancel);
        assert!(Cache::default().pages(reader, coordinates, &hits).is_none());
        assert_eq!(calls.get(), 205);
    }
}
