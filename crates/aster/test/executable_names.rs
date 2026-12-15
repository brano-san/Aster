use super::*;

#[test]
fn suggestions_single_refresh() {
    let cache = Mutex::new(None);
    let mut blocked = 0;
    let mut scans = 0;
    for key in ["a", "b"] {
        for _ in 0..100 {
            let result = lookup("buil", &cache, key.into(), "ext".into(), |path, _| {
                scans += 1;
                blocked += usize::from(cache.try_lock().is_err());
                assert_eq!(path, key);
                vec!["build".into()]
            });
            assert_eq!(result.as_deref(), Some("build"));
        }
    }
    eprintln!("suggestions=200 scans={scans} scans_under_lock={blocked}");
    assert_eq!((scans, blocked), (2, 0));
}
