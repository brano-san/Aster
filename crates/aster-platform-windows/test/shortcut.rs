use super::*;
use crate::shell_link::APP_ID;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

#[test]
fn saves_refreshes_and_removes_a_shortcut_with_the_app_id() {
    let _com = windows_core::init_sta().unwrap();
    let dir = std::env::temp_dir().join(format!("aster-shortcut-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let shortcut = dir.join("Aster.lnk");
    let first = std::env::current_exe().unwrap();
    let second = dir.join("aster-moved.exe");
    std::fs::copy(&first, &second).unwrap();
    assert!(!update(&shortcut, &first, None).unwrap());
    assert!(update(&shortcut, &first, Some(true)).unwrap());
    let link = load(&shortcut).unwrap();
    assert!(same_path(&target(&link).unwrap(), &first));
    let mut icon = [0; 32768];
    let mut icon_index = -1;
    unsafe { link.GetIconLocation(&mut icon, &mut icon_index).unwrap() };
    let icon_end = icon.iter().position(|&unit| unit == 0).unwrap();
    assert!(same_path(&PathBuf::from(OsString::from_wide(&icon[..icon_end])), &first));
    assert_eq!(icon_index, 0);
    let store: IPropertyStore = link.cast().unwrap();
    let app_id = unsafe { store.GetValue(&PKEY_AppUserModel_ID).unwrap() };
    assert_eq!(app_id.to_string(), unsafe { APP_ID.to_string().unwrap() });
    assert!(update(&shortcut, &first, Some(true)).unwrap());
    assert!(!update(&shortcut, &second, None).unwrap());
    assert!(points_to(&shortcut, &first));
    let other_spelling = PathBuf::from(second.display().to_string().to_uppercase());
    assert!(same_path(&second, &other_spelling));
    assert!(!same_path(&first, &second));
    assert!(!update(&shortcut, &first, Some(false)).unwrap());
    assert!(!shortcut.exists());
    std::fs::remove_file(second).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn nested_sta_keeps_outer_apartment_alive() {
    std::thread::spawn(|| {
        use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
        let outer = windows_core::init_sta().unwrap();
        drop(windows_core::init_sta().unwrap());
        drop(shell_link::new().unwrap());
        assert_eq!(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }, RPC_E_CHANGED_MODE);
        drop(outer);
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            CoUninitialize();
        }
    }).join().unwrap();
}

#[test]
fn redirected_programs_respects_foreign_links() {
    let _sta = windows_core::init_sta().unwrap();
    let dir = std::env::temp_dir().join(format!("aster-redirected-{}", std::process::id()));
    let old = dir.join("legacy.lnk");
    let new = dir.join("redirected").join("Aster.lnk");
    let exe = std::env::current_exe().unwrap();
    let other = dir.join("other.exe");
    update(&old, &exe, Some(true)).unwrap();
    update(&new, &other, Some(true)).unwrap();
    let original = std::fs::read(&new).unwrap();
    assert!(!update_menu(&new, Some(&old), &exe, None).unwrap());
    assert!(update_menu(&new, Some(&old), &exe, Some(true)).is_err());
    assert!(!update_menu(&new, Some(&old), &exe, Some(false)).unwrap());
    assert_eq!(std::fs::read(&new).unwrap(), original);
    assert!(points_to(&old, &exe));
    update(&new, &other, Some(false)).unwrap();
    assert!(update_menu(&new, Some(&old), &exe, None).unwrap());
    assert!(points_to(&new, &exe));
    assert!(!old.exists());
    update(&new, &exe, Some(false)).unwrap();
    std::fs::remove_dir(new.parent().unwrap()).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
