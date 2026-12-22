use super::*;

#[test]
fn portal_values_map_to_theme_and_animations() {
    let nested = |value: Variant<'static>| Variant::Variant(Box::new(Variant::Variant(Box::new(value))));
    for (scheme, dark) in [(0, false), (1, true), (2, false)] {
        assert_eq!(setting(APPEARANCE, COLOR_SCHEME, &Variant::U32(scheme)), Some(Setting::Dark(dark)));
        assert_eq!(setting(APPEARANCE, COLOR_SCHEME, &nested(Variant::U32(scheme))), Some(Setting::Dark(dark)));
    }
    assert_eq!(setting(SCHEMA, KEY, &nested(Variant::Bool(false))), Some(Setting::Animations(false)));
    assert_eq!(setting(APPEARANCE, COLOR_SCHEME, &Variant::Bool(true)), None);
    assert_eq!(setting(SCHEMA, COLOR_SCHEME, &Variant::U32(1)), None);
}

#[test]
fn portal_signals_report_every_change_once() {
    let state = Settings::default();
    let events: Vec<_> = [(APPEARANCE, COLOR_SCHEME, Variant::U32(0)), (APPEARANCE, COLOR_SCHEME, Variant::U32(2)), (SCHEMA, KEY, Variant::Bool(false)),
        (SCHEMA, KEY, Variant::Bool(false)), (SCHEMA, "font-name", Variant::Bool(true)), (SCHEMA, KEY, Variant::Bool(true)), (APPEARANCE, COLOR_SCHEME, Variant::U32(1))]
        .into_iter().filter_map(|body| changed(&Message::signal(PATH, INTERFACE, "SettingChanged").build(&body).unwrap()))
        .filter_map(|setting| state.apply(setting)).collect();
    assert_eq!(events, [Event::ThemeChanged { dark: false }, Event::Animations(false), Event::Animations(true), Event::ThemeChanged { dark: true }]);
}

#[test]
fn parses_plain_and_portal_booleans() {
    for (input, expected) in [
        ("true\n", true),
        ("false\n", false),
        ("(<true>,)\n", true),
        (" (<<false>>, ) \n", false),
    ] {
        assert_eq!(parse(input), Some(expected), "{input:?}");
    }
}

#[test]
fn rejects_invalid_and_non_boolean_values() {
    for input in ["", "not true", "true false", "'false'", "(<'true'>,)", "(<false>, <true>)", "(<false>,", "(<true>)", "<false>>"] {
        assert_eq!(parse(input), None, "{input:?}");
    }
}
