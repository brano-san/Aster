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
