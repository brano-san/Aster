use super::preferred;

#[test]
fn touching_survives_nested_and_crossing_ranges_lose() {
    let first = [(2, 5), (7, 9), (12, 16)];
    let second = [(1, 2), (3, 4), (5, 7), (8, 14), (16, 20)];
    let merged = preferred(first, second, |&r| r).collect::<Vec<_>>();
    assert_eq!(merged, [(1, 2), (2, 5), (5, 7), (7, 9), (12, 16), (16, 20)]);
    assert_eq!(preferred(first, [(0, 17)], |&r| r).collect::<Vec<_>>(), first);
}

#[test]
fn merging_stops_at_the_requested_prefix() {
    let mut read = 0;
    let low = (0..10000).map(|i| (i, i + 1)).inspect(|_| read += 1);
    assert_eq!(preferred([(100, 200)], low, |&r| r).take(4).count(), 4);
    assert_eq!(read, 4);
}
