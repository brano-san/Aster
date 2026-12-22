use super::*;

#[test]
fn notices_stay_long_enough_to_read_and_tab_names_stay_brief() {
    let now = Instant::now();
    let lasting = |text: &str, tab_name| Toast::new(text.to_owned(), now, crate::app::TOAST, tab_name).fade_at - now;
    assert_eq!(lasting("Copied", false), Duration::from_millis(1500));
    assert!(lasting(&"x".repeat(60), false) >= Duration::from_secs(4));
    assert_eq!(lasting(&"x".repeat(5000), false), Duration::from_secs(8));
    assert_eq!(lasting(&"x".repeat(60), true), crate::app::TOAST);
    assert_eq!(Toast::new("short".into(), now, Duration::from_secs(12), false).fade_at - now, Duration::from_secs(12));
}
