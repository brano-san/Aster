use super::*;

unsafe extern "C" fn allocation_failed() -> *mut c_void {
    std::ptr::null_mut()
}

#[test]
fn missing_font_allocations_return_empty_results() {
    let Some(mut fonts) = Fontconfig::load() else { return };
    fonts.api.object_set_create = allocation_failed;
    assert!(fonts.families(false).is_empty());
    fonts.api.pattern_create = allocation_failed;
    assert!(fonts.families(true).is_empty());
    assert!(fonts.query("sans-serif", WEIGHT_REGULAR, 100, 0).is_none());
}
