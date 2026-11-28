use super::*;

#[test]
fn hint_opens_at_the_delay_and_has_no_deadline_once_visible() {
    let now = Instant::now();
    let due = now + Duration::from_millis(400);
    let mut hint = ChordHint::default();
    hint.wait(now);
    assert_eq!(hint.deadline(), Some(due));
    assert_eq!(hint.opened_at(due - Duration::from_millis(1)), None);
    assert_eq!(hint.opened_at(due), Some(due));
    assert!(hint.reveal(due));
    assert!(!hint.reveal(due + Duration::from_secs(1)));
    assert!(hint.deadline().is_none());
    assert_eq!(hint.opened_at(due + Duration::from_secs(1)), Some(due));
}

#[test]
fn escape_cancels_only_while_a_chord_is_pending() {
    assert!(cancels(Key::Escape, true));
    assert!(!cancels(Key::Escape, false));
    assert!(!cancels(Key::Enter, true));
}

#[test]
fn more_row_replaces_the_eighth_continuation_only_on_overflow() {
    assert_eq!(visible_rows(0, 8), (0, 0));
    assert_eq!(visible_rows(8, 8), (8, 0));
    assert_eq!(visible_rows(9, 8), (7, 2));
    assert_eq!(visible_rows(12, 4), (3, 9));
}

#[test]
fn hint_geometry_centers_inside_content_and_limits_rows_in_short_windows() {
    let content = Rect::new(220.0, 32.0, 780.0, 220.0);
    let capacity = row_capacity(content, 1.0, 20.0);
    assert_eq!(capacity, 6);
    let (frame, lines) = geometry(content, 1.0, 200.0, 20.0, capacity);
    assert_eq!(frame, Rect::new(496.0, 62.0, 228.0, 176.0));
    assert_eq!(lines, Rect::new(510.0, 70.0, 200.0, 160.0));
    assert_eq!(row_capacity(Rect::new(0.0, 32.0, 100.0, 45.0), 1.0, 20.0), 0);
}
