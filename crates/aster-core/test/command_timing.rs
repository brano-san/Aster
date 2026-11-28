use super::*;

#[test]
fn threshold_applies_only_to_tabs_out_of_view() {
    let threshold = Duration::from_secs(5);
    assert!(!should_notify_long(threshold, 0, false));
    assert!(!should_notify_long(threshold - Duration::from_millis(1), 5, false));
    assert!(should_notify_long(threshold, 5, false));
    assert!(should_notify_long(threshold + Duration::from_secs(1), 5, false));
    assert!(!should_notify_long(threshold, 5, true));
}

#[test]
fn durations_use_at_most_two_short_units() {
    for (seconds, expected) in [(0, "0 s"), (42, "42 s"), (60, "1 min"), (185, "3 min 5 s"), (3600, "1 h"), (3725, "1 h 2 min")] {
        assert_eq!(format_duration(Duration::from_secs(seconds)), expected);
    }
}
