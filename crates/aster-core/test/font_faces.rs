use super::*;

#[test]
fn ranges_parse_unicode_bounds_and_try_matching_families_in_config_order() {
    let range = |a: &str, b: &str, name: &str| FontRange { start: a.into(), end: b.into(), family: name.into() };
    let config = crate::config::Terminal { font_ranges: vec![
        range("U+E001", "0xE020", "Symbols"), range("0xE000", "U+E0FF", "Fallback"),
        range("U+D800", "U+E000", "Invalid"), range("U+0042", "U+0041", "Backwards"),
    ], ..Default::default() };
    let plan = config.font_plan();
    assert_eq!(plan.ranges.len(), 2);
    assert_eq!(plan.ranges_for('\u{e001}').map(|i| plan.ranges[i].2.as_str()).collect::<Vec<_>>(), ["Symbols", "Fallback"]);
    assert_eq!(plan.ranges_for('X').count(), 0);
}

#[test]
fn face_weights_are_sorted_and_include_a_missing_current_weight_once() {
    let faces = [700, 400, 400].map(|weight| FontFace { weight, style: 0, stretch: 5 });
    let mut faces = faces.to_vec();
    faces.extend([FontFace { weight: 900, style: 2, stretch: 5 }, FontFace { weight: 600, style: 0, stretch: 3 }]);
    assert_eq!(weights(&faces, 600, 3), [(600, true)]);
    assert_eq!(weights(&faces, 350, 5), [(350, false), (400, true), (700, true)]);
    assert_eq!(weights(&faces, 400, 5), [(400, true), (700, true)]);
}

#[test]
fn features_obey_ligature_policy_and_axes_accept_integer_or_fractional_values() {
    let config = crate::config::Config::parse(r#"
[font]
features = ["ss01", "cv05", "liga", "-calt", "-zero", "zero", "too-long"]
variations = { wght = 450, wdth = 92.5, invalid = 1 }
"#).unwrap();
    let plan = config.font_plan();
    assert_eq!(config.font.invalid_tags().count(), 2);
    assert_eq!(plan.variations, [(*b"wdth", 92.5), (*b"wght", 450.0)]);
    for enabled in [false, true] {
        let tags = plan.features_for(enabled).collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(tags.len(), 5);
        assert_eq!(tags[b"liga"], u32::from(enabled));
        assert_eq!(tags[b"calt"], 0);
        assert_eq!(tags[b"zero"], 1);
    }
    assert_eq!(crate::config::Config::parse(&config.to_text()).unwrap().font_plan(), plan);
}
