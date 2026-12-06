use super::*;

#[test]
fn child_environment_restores_the_original_driver_and_discards_internal_markers() {
    for original in [None, Some(""), Some("0")] {
        let vars = [(DRIVER, "1"), ("ASTER_PREVIOUS_LIBGL_ALWAYS_SOFTWARE", "unused"), ("TERM", "vt100")];
        let original = original.map(OsString::from);
        let child: std::collections::BTreeMap<_, _> = restored(vars.into_iter().map(|(k, v)| (k.into(), v.into())), Some(&original)).collect();
        assert_eq!(child.get(OsStr::new(DRIVER)), original.as_ref());
        assert_eq!(child.get(OsStr::new("TERM")).unwrap(), "vt100");
        assert_eq!(child.len(), 1 + usize::from(original.is_some()));
    }
}

#[test]
fn relaunch_restores_the_original_driver_with_software_disabled() {
    for previous in [None, Some(OsStr::new("")), Some(OsStr::new("0")), Some(OsStr::new("1"))] {
        let mut restart = Command::new("aster");
        child_driver(&mut restart, previous, true);
        let marker = restart.get_envs().find(|(k, _)| *k == MARKER).unwrap().1.unwrap().to_owned();
        assert_eq!(original_driver(Some(marker), Some("1".into())).as_deref(), previous);
        let mut child = Command::new("shell");
        child_driver(&mut child, previous, false);
        assert!(child.get_envs().any(|(k, value)| k == DRIVER && value == previous));
        assert!(child.get_envs().any(|(k, value)| k == MARKER && value.is_none()));
    }
}
