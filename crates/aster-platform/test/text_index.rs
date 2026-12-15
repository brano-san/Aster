use super::*;

thread_local! {
    pub static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn unicode_seek_work_is_bounded() {
    let value = "界🙂".repeat(6000);
    let index = Index::new(&value);
    STEPS.set(0);
    for _ in 0..1000 {
        assert_eq!(index.byte(&value, 11999), value.len() - 4);
    }
    eprintln!("unicode_seeks=1000 prefix_steps={}", STEPS.get());
    assert!(STEPS.get() <= 64000);
}

#[test]
fn seeks_clamp_empty_ascii_and_unicode() {
    for s in ["", "ab", &"🙂界".repeat(90)] {
        let index = Index::new(s);
        for position in 0..=s.chars().count() + 1 {
            assert_eq!(index.byte(s, position), s.char_indices().nth(position).map_or(s.len(), |(byte, _)| byte));
        }
    }
}

#[test]
fn compact_points_bound_dense_and_sparse_navigation() {
    for limit in [2,3,100,10000] {
        let points = Points::new(9999, (0..9999).step_by(3), limit);
        assert!(points.bytes() <= limit * size_of::<u32>());
        let resume = |at| (at..=9999).step_by(3);
        for position in 0..=9999 {
            let at = points.before(position, resume);
            assert_eq!(at, position / 3);
            assert_eq!(points.at(at, resume), Some(at * 3));
        }
    }
    let empty = Points::new(0, std::iter::empty(), 2);
    assert_eq!(empty.last(), 0);
    assert_eq!(empty.at(1, |_| 0..0), None);
    if let Some(end) = (u32::MAX as usize).checked_add(8) {
        let points = Points::new(end, std::iter::empty(), 2);
        assert_eq!(points.at(1, |_| std::iter::once(end)), Some(end));
    }
}
