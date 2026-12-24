use super::*;
use std::cell::RefCell;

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

fn startup(failures: usize, keep: bool) -> (bool, Vec<String>) {
    let log = RefCell::new(Vec::new());
    let left = Cell::new(failures);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let going = runtime.block_on(report_current(
        async |_, key| {
            log.borrow_mut().push(format!("ask {key}"));
            if key != COLOR_SCHEME { return None; }
            if left.get() > 0 { left.set(left.get() - 1); return None; }
            Some(Setting::Dark(false))
        },
        || { log.borrow_mut().push("local".into()); Some(Setting::Animations(false)) },
        |setting| { log.borrow_mut().push(format!("{setting:?}")); keep },
    ));
    (going, log.into_inner())
}

#[test]
fn the_theme_is_reported_before_animations_are_read() {
    assert_eq!(startup(0, true), (true, ["ask color-scheme", "Dark(false)", "ask enable-animations", "local", "Animations(false)"].map(String::from).into()));
    assert_eq!(startup(0, false), (false, ["ask color-scheme", "Dark(false)"].map(String::from).into()));
}

#[test]
fn a_failed_theme_read_is_repeated_once() {
    assert_eq!(startup(1, true).1, ["ask color-scheme", "ask color-scheme", "Dark(false)", "ask enable-animations", "local", "Animations(false)"]);
    assert_eq!(startup(2, true).1, ["ask color-scheme", "ask color-scheme", "ask enable-animations", "local", "Animations(false)"]);
}

#[test]
fn a_settings_program_that_does_not_end_is_abandoned() {
    let started = std::time::Instant::now();
    assert_eq!(query("sleep", &["30"], Duration::from_millis(100)), None);
    assert!(started.elapsed() < Duration::from_secs(15));
    assert_eq!(query("echo", &["false"], Duration::from_secs(15)), Some(false));
    assert_eq!(query("false", &[], Duration::from_secs(15)), None);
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
