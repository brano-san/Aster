use super::*;

#[test]
fn mouse_changes_do_not_update_terminal_or_theme_and_respect_version() {
    let old = Config::default();
    let mut next = crate::settings::set(&old, "mouse.wheel-lines", Value::Integer(9)).unwrap();
    assert_eq!(next.mouse.wheel_lines, 9);
    assert!(!style(&old, &next));
    assert!(!terminal_options(&old, &next));
    next.terminal.images_memory_mb += 1;
    assert!(terminal_options(&old, &next));
    assert!(!style(&old, &next));
    next.font.faint_opacity = 0.31;
    assert!(style(&old, &next));
    next.version = u32::MAX;
    assert!(crate::settings::set(&next, "mouse.wheel-lines", Value::Integer(2)).is_err());
}

#[test]
fn section_updates_preserve_other_fields_and_reject_wrong_types() {
    let mut config = Config::default();
    config.profiles.push(crate::profile::Profile::new("one", "One", "shell", &[]));
    for (key, value) in [("terminal.font-size", Value::Float(18.0)), ("appearance.opacity", Value::Float(0.7)), ("mouse.wheel-lines", Value::Integer(4))] {
        let next = crate::settings::set(&config, key, value.clone()).unwrap();
        let mut table = Value::try_from(&config).unwrap();
        let (section, field) = key.split_once('.').unwrap();
        table[section][field] = value;
        let expected: Config = table.try_into().unwrap();
        assert_eq!(next.profiles, config.profiles);
        assert_eq!(Value::try_from(&next).unwrap(), Value::try_from(&expected).unwrap());
        assert!(crate::settings::set(&config, key, Value::Boolean(false)).is_err());
    }
}
