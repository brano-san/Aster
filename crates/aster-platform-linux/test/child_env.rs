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
