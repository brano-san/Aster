use super::*;

#[test]
fn fallback_publishes_only_at_coverage_or_end() {
    let mut start = 0;
    let mut publishes = 0;
    while start < 128 {
        let batch = scan(start..128, |_| false, || false);
        start += batch.len();
        publishes += 1;
    }
    eprintln!("fallback_candidates={start} publications={publishes}");
    assert_eq!(publishes, 1);
    assert_eq!(scan(0..128, |&i| i == 64, || false).len(), 65);
    assert_eq!(scan(0..128, |_| false, || true).len(), 16);
}

#[test]
fn fallback_keys_are_bounded_and_compare_style_and_character() {
    let mut cache = Cache::default();
    let mut keys = 0;
    for c in (0..).filter_map(char::from_u32).take(100_000) {
        for bold in [false, true] {
            let face = if bold { 7 } else { u16::MAX };
            cache.insert((c, bold), face);
            assert_eq!(cache.get(&(c, bold)), Some(&face));
            keys += 1;
        }
    }
    let bytes = cache.buckets.capacity() * std::mem::size_of::<Bucket>();
    eprintln!("fallback_keys={keys} storage_bytes={bytes}");
    assert!(bytes <= 16384 * std::mem::size_of::<((char, bool), u16)>());
    assert_eq!(cache.buckets.len(), BUCKETS);
    cache.insert(('Z', false), 23);
    cache.insert(('Z', true), 34);
    assert_eq!(cache.get(&('Z', false)), Some(&23));
    assert_eq!(cache.get(&('Z', true)), Some(&34));
    let index = cache.index('Z');
    let colliding = (0..).filter_map(char::from_u32).filter(|&c| c != 'Z' && cache.index(c) == index).take(2).collect::<Vec<_>>();
    for c in colliding { cache.insert((c, false), 4); }
    assert_eq!(cache.get(&('Z', false)), None);
    cache.clear();
    assert!(cache.is_empty());
    assert_eq!(cache.get(&('Z', true)), None);
}
