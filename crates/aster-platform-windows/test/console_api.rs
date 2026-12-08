use super::*;

#[test]
fn bundle_requires_opt_in_both_files_exports_and_successful_creation() {
    let handle = HPCON(17);
    assert!(choose(false, || panic!("disabled"), |_: &()| Some(handle)).is_none());
    for available in [false, true] {
        assert!(choose(true, || available.then_some(()), |_| None).is_none());
    }
    assert_eq!(choose(true, || Some(1), |_| Some(handle)), Some((1, handle)));
}
