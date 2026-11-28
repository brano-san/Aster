use super::*;

#[test]
fn speed_tracks_signed_distance_in_rows_and_caps_at_twenty() {
    for (distance, expected) in [(0.0, 0), (0.1, 1), (-0.1, -1), (16.0, 1), (16.1, 2), (-48.0, -3), (320.0, 20), (-640.0, -20)] {
        assert_eq!(lines_per_tick(distance, 16.0), expected);
    }
    assert_eq!(lines_per_tick(40.0, 0.0), 0);
    assert_eq!(lines_per_tick(f32::NAN, 16.0), 0);
}
