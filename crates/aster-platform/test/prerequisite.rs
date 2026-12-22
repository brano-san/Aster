pub(crate) fn prerequisite<T>(found: Option<T>, name: &str) -> Option<T> {
    checked(found, name, std::env::var_os("ASTER_REQUIRE_TEST_PREREQUISITES").is_some())
}

fn checked<T>(found: Option<T>, name: &str, required: bool) -> Option<T> {
    if found.is_none() {
        assert!(!required, "{name} is required by this test run");
        eprintln!("SKIPPED: {name} is not available");
    }
    found
}

#[test]
fn a_missing_prerequisite_is_skipped_only_when_it_is_not_required() {
    assert_eq!(checked(Some(1), "library", true), Some(1));
    assert_eq!(checked(None::<u8>, "library", false), None);
    assert!(std::panic::catch_unwind(|| checked(None::<u8>, "library", true)).is_err());
}
