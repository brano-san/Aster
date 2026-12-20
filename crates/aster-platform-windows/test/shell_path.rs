use super::*;

#[test]
fn known_folder_preserves_unpaired_utf16() {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::SHStrDupW;
    let units = [67, 58, 92, 0xd812, 0];
    let path = unsafe {
        let copy = SHStrDupW(windows::core::PCWSTR(units.as_ptr())).unwrap();
        TaskString::take(copy).unwrap().path()
    };
    assert_eq!(path.as_os_str().encode_wide().collect::<Vec<_>>(), units[..4]);
    assert!(unsafe { TaskString::take(PWSTR::null()) }.is_err());
}
