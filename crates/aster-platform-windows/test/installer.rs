use super::*;

#[test]
fn accepts_both_setup_filename_forms_case_insensitively() {
    for name in ["Aster-Setup.exe", "ASTER-SETUP-0.10.0.exe", "aster-0.10.0-x86_64-windows-setup.EXE"] {
        assert_eq!(parse(&[], Some(Path::new(name))), Some(Ok(Action::Install { silent: false })));
    }
    assert_eq!(parse(&[], Some(Path::new("aster.exe"))), None);
}

#[test]
fn parses_only_supported_installer_flags() {
    let parse = |args: &[&str]| super::parse(&args.iter().map(ToString::to_string).collect::<Vec<_>>(), None);
    assert_eq!(parse(&["--install", "--silent"]), Some(Ok(Action::Install { silent: true })));
    assert_eq!(parse(&["--uninstall"]), Some(Ok(Action::Uninstall { silent: false })));
    assert_eq!(parse(&["--install", "--unknown"]), Some(Err(())));
    assert_eq!(parse(&["run", "--install"]), None);
}

#[test]
fn derives_the_user_install_paths() {
    let paths = InstallPaths::new(Path::new(r"C:\Some User\Local"));
    assert_eq!(paths.dir, Path::new(r"C:\Some User\Local\Programs\Aster"));
    assert_eq!(paths.exe, Path::new(r"C:\Some User\Local\Programs\Aster\aster.exe"));
}

#[test]
fn accepts_a_custom_directory_but_rejects_roots_and_relative_paths() {
    let paths = InstallPaths::from_dir(PathBuf::from(r"D:\My Apps\Aster")).unwrap();
    assert_eq!(paths.exe, Path::new(r"D:\My Apps\Aster\aster.exe"));
    for path in [r"D:\", r"D:\Apps\..", r"D:Apps", r"Apps\Aster", r"\\server\share\Aster", r"D:\Apps\Aster:test"] {
        assert!(InstallPaths::from_dir(PathBuf::from(path)).is_err(), "{path}");
    }
}

#[test]
fn plans_uninstall_registration_and_rounds_size_up() {
    let paths = InstallPaths::new(Path::new(r"C:\Some User\Local"));
    let values = uninstall_values(&paths, "1.2.3", 1025);
    assert_eq!(values.len(), 11);
    assert_eq!(values[0], ("DisplayName", Value::text("Aster")));
    assert_eq!(values[1], ("Publisher", Value::text("Aster")));
    assert_eq!(values[2], ("DisplayIcon", Value::text(paths.exe.with_extension("exe,0"))));
    assert_eq!(values[3], ("InstallLocation", Value::text(&paths.dir)));
    assert_eq!(values[4], ("URLInfoAbout", Value::text(ABOUT)));
    assert_eq!(values[5], ("UninstallString", Value::text(r#""C:\Some User\Local\Programs\Aster\aster.exe" --uninstall"#)));
    assert_eq!(values[6], ("QuietUninstallString", Value::text(r#""C:\Some User\Local\Programs\Aster\aster.exe" --uninstall --silent"#)));
    assert_eq!(values[7], ("NoModify", Value::Dword(1)));
    assert_eq!(values[8], ("NoRepair", Value::Dword(1)));
    assert_eq!(values[9], ("DisplayVersion", Value::text("1.2.3")));
    assert_eq!(values[10], ("EstimatedSize", Value::Dword(2)));
}

#[test]
fn deferred_removal_preserves_other_files_in_a_custom_directory() {
    let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(".tmp");
    fs::create_dir_all(&scratch).unwrap();
    let dir = scratch.canonicalize().unwrap().join(format!("Aster & %TEMP% !{}", std::process::id()));
    let install = dir.join("Programs").join("Aster");
    let settings = dir.join("Roaming").join("Aster");
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&settings).unwrap();
    let retired = install.join("aster-uninstall-0123");
    for name in ["aster.exe", "conpty.dll", "OpenConsole.exe", "THIRD-PARTY-LICENSES.txt"] { fs::write(retired_name(&retired, name), "installed").unwrap(); }
    fs::write(install.join("notes.txt"), "user data").unwrap();
    fs::write(install.join("aster-uninstall-0124-aster.exe"), "another removal").unwrap();
    fs::write(settings.join("config.toml"), "settings").unwrap();
    let console = std::os::windows::fs::OpenOptionsExt::share_mode(fs::OpenOptions::new().read(true), 0x1).open(retired_name(&retired, "OpenConsole.exe")).unwrap();
    let held = std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_millis(1500)); drop(console); });

    assert!(delete_after_exit(&retired).unwrap().wait().unwrap().success());
    held.join().unwrap();
    assert_eq!(fs::read_dir(&install).unwrap().count(), 2);
    assert!(install.join("notes.txt").exists());
    assert!(install.join("aster-uninstall-0124-aster.exe").exists());
    assert!(settings.join("config.toml").exists());

    fs::remove_file(install.join("notes.txt")).unwrap();
    fs::remove_file(install.join("aster-uninstall-0124-aster.exe")).unwrap();
    fs::write(retired_name(&retired, "aster.exe"), "installed").unwrap();
    assert!(delete_after_exit(&retired).unwrap().wait().unwrap().success());
    assert!(!install.exists());
    fs::remove_file(settings.join("config.toml")).unwrap();
    fs::remove_dir(settings).unwrap();
    fs::remove_dir(dir.join("Programs")).unwrap();
    fs::remove_dir(dir.join("Roaming")).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn setup_installs_the_console_pair_and_the_notices_beside_the_program() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp").join(format!("L9-setup-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("setup.exe");
    fs::write(&source, b"program").unwrap();
    let sample: [(&str, &[u8]); 3] = [(CONSOLE_FILES[0], b"api"), (CONSOLE_FILES[1], b"host"), (NOTICES_FILE, b"notices")];
    let files = if SETUP_FILES.is_empty() { &sample } else { SETUP_FILES };
    assert_eq!(files.iter().map(|(name, _)| *name).collect::<Vec<_>>(), sample.map(|(name, _)| name));
    fs::create_dir(dir.join(CONSOLE_FILES[1])).unwrap();
    assert!(install_payload(&dir, &source, files).is_err());
    assert!(!dir.join(CONSOLE_FILES[0]).exists());
    assert!(!dir.join(BINARY).exists());
    fs::remove_dir(dir.join(CONSOLE_FILES[1])).unwrap();
    install_payload(&dir, &source, files).unwrap();
    for (name, data) in files {
        assert_eq!(fs::read(dir.join(name)).unwrap(), *data);
        fs::remove_file(dir.join(name)).unwrap();
    }
    assert_eq!(fs::read(dir.join(BINARY)).unwrap(), b"program");
    fs::remove_file(dir.join(BINARY)).unwrap();
    fs::remove_file(source).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn unsolicited_dialog_init_cannot_replace_window_data() {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let hwnd = CreateWindowExW(Default::default(), windows::core::w!("STATIC"), windows::core::w!(""), WS_POPUP,
            0, 0, 10, 10, None, None, None, None).unwrap();
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 5);
        wizard::dialog(hwnd, WM_INITDIALOG, Default::default(), Default::default());
        let value = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        DestroyWindow(hwnd).unwrap();
        assert_eq!(value, 5);
    }
}

#[test]
fn setup_avoids_stale_staging_and_restores_both_console_files() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp").join(format!("setup transaction {}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let stale = dir.join(format!("aster-{}.tmp", std::process::id()));
    fs::create_dir(&stale).unwrap();
    let source = dir.join("source");
    fs::write(&source, b"new").unwrap();
    let result = install_payload(&dir, &source, &[]);
    fs::remove_dir(stale).unwrap();
    if let Err(error) = result {
        fs::remove_file(source).unwrap();
        fs::remove_dir(dir).unwrap();
        panic!("{error}");
    }
    fs::remove_file(dir.join(BINARY)).unwrap();
    fs::create_dir(dir.join(BINARY)).unwrap();
    for name in CONSOLE_FILES { fs::write(dir.join(name), name).unwrap(); }
    assert!(install_payload(&dir, &source, &CONSOLE_FILES.map(|name| (name, b"new".as_slice()))).is_err());
    for name in CONSOLE_FILES {
        assert_eq!(fs::read(dir.join(name)).unwrap(), name.as_bytes());
        fs::remove_file(dir.join(name)).unwrap();
    }
    fs::remove_dir(dir.join(BINARY)).unwrap();
    fs::remove_file(source).unwrap();
    fs::remove_dir(dir).unwrap();
}
