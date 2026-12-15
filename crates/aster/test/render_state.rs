use super::*;

#[test]
fn initial_surface_retry_starts_pending_pane_once() {
    let now = Instant::now();
    let mut surface = Retry::default();
    assert!(surface.ready());
    assert_eq!(surface.schedule(now, 15), 15);
    assert_eq!(surface.failed(now), Some(15));
    assert!(!surface.ready());
    assert_eq!(surface.timer(now + Duration::from_millis(15)), (false, Some(85)));
    assert_eq!(surface.schedule(now + Duration::from_millis(20), 200), 80);
    let mut starts = 0;
    for ms in [100, 101, 220] {
        if surface.timer(now + Duration::from_millis(ms)).0 {
            assert!(surface.ready());
            surface.restored();
            starts += 1;
        }
    }
    assert_eq!(starts, 1);
    assert!(surface.ready());
}

#[test]
fn persistent_surface_failure_stops_retrying() {
    let mut now = Instant::now();
    let mut surface = Retry::default();
    for delay in DELAYS {
        assert_eq!(surface.failed(now), Some(delay as u32));
        assert!(!surface.shown());
        now += Duration::from_millis(delay);
        assert_eq!(surface.timer(now), (true, None));
    }
    assert_eq!(surface.failed(now), None);
    assert!(!surface.ready());
    assert_eq!(surface.timer(now + Duration::from_secs(60)), (false, None));
    assert!(surface.shown());
    assert!(surface.ready());
    assert_eq!(surface.failed(now), Some(100));
}
