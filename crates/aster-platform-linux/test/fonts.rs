use super::*;
use crate::prerequisite::prerequisite;

unsafe extern "C" fn allocation_failed() -> *mut c_void {
    std::ptr::null_mut()
}

#[test]
fn missing_font_allocations_return_empty_results() {
    let Some(mut fonts) = prerequisite(Fontconfig::load(), "libfontconfig.so.1") else { return };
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

unsafe extern "C" fn reject_property(_: Pointer, _: *const c_char, _: c_int) -> c_int { 0 }

#[test]
fn incomplete_patterns_are_never_matched_or_listed() {
    let Some(mut fonts) = prerequisite(Fontconfig::load(), "libfontconfig.so.1") else { return };
    fonts.api.add_integer = reject_property;
    assert!(fonts.query("sans-serif", WEIGHT_REGULAR, 100, 0).is_none());
    assert!(fonts.families(true).is_empty());
}

#[test]
fn copied_font_path_survives_pattern_drop_without_utf8_conversion() {
    let Some(fonts) = prerequisite(Fontconfig::load(), "libfontconfig.so.1") else { return };
    let path = b"/fonts/\xff.ttf\0";
    let file = {
        let pattern = fonts.pattern().unwrap();
        assert_ne!(unsafe { (fonts.api.add_string)(pattern.1, FILE.as_ptr(), path.as_ptr()) }, 0);
        pattern.view().file().unwrap()
    };
    assert_eq!(file.path.as_os_str().as_bytes(), &path[..path.len() - 1]);
}
