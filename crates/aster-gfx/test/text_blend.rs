use super::*;

#[test]
fn linear_and_srgb_round_trip_including_the_transfer_breakpoint() {
    for v in [0.0,0.01,0.04045,0.2,0.5,0.8,1.0] { assert!((srgb(linear(v))-v).abs() < 0.00001); }
    assert!((srgb(0.5)-0.735357).abs() < 0.00001);
}

#[test]
fn classic_blend_preserves_coverage_and_corrected_contrast_changes_with_polarity() {
    let classic = TextBlend { mode: Blending::Classic, thicken: false };
    let corrected = TextBlend { mode: Blending::Corrected, ..classic };
    for i in 0..=100 {
        let a = i as f32/100.0;
        assert_eq!(classic.coverage(a,0.2,0.8),a*1.5/(a*0.5+1.0));
        assert!(corrected.coverage(a,0.02,0.94) >= a);
        assert!(corrected.coverage(a,0.94,0.02) <= a);
        let thick = TextBlend { thicken: true, mode: Blending::Linear };
        assert!((a..=1.0).contains(&thick.coverage(a,0.2,0.8)));
    }
}
