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

#[test]
fn loaded_font_bytes_survive_in_place_overwrite() {
    let path = std::env::temp_dir().join(format!("aster-font-{}", std::process::id()));
    let mut file = File::create_new(&path).unwrap();
    use std::io::{Seek, Write};
    file.write_all(&[1; 16]).unwrap();
    let data = map_file(&path).unwrap();
    file.rewind().unwrap();
    file.write_all(&[2; 16]).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(data, &[1; 16]);
}

#[test]
fn font_budget_rejects_excess_and_overflow() {
    assert!(!fits_font_budget(usize::MAX, 80));
    assert!(!fits_font_budget(0, MAX_FONT + 1));
    assert!(fits_font_budget(MAX_FONTS - 12, 12));
    assert!(!fits_font_budget(MAX_FONTS - 11, 12));
}

unsafe extern "C" fn reject_property(_: Pointer, _: *const c_char, _: c_int) -> c_int { 0 }

#[test]
fn incomplete_patterns_are_never_matched_or_listed() {
    let Some(mut fonts) = Fontconfig::load() else { return };
    fonts.api.add_integer = reject_property;
    assert!(fonts.query("sans-serif", WEIGHT_REGULAR, 100, 0).is_none());
    assert!(fonts.families(true).is_empty());
}
