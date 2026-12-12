use super::*;

#[test]
fn desktop_exec_escapes_each_argument() {
    assert_eq!(exec("/opt/Aster $test/aster", &["profile", "a\"b", "a\\b", "a`b", "%f;\n"]), r#""/opt/Aster \\$test/aster" profile "a\\"b" "a\\\\b" "a\\`b" "%%f;\n""#);
    assert_eq!(exec("/home/ann/.local/bin/aster", &["--hidden", "50%", ""]), r#"/home/ann/.local/bin/aster --hidden 50%% """#);
}

#[test]
fn desktop_actions_use_unique_ids_and_exact_profile_names() {
    let text = launcher("/opt/Aster/aster", &["Work; dev".into(), "Name\n[Entry]".into()]);
    assert!(text.contains("StartupWMClass=aster\n"));
    assert!(text.contains("X-TerminalArgExec=-e\nX-TerminalArgDir=--working-directory\n"));
    assert!(text.contains("Actions=new-window;profile-0;profile-1;\n"));
    assert!(text.contains("[Desktop Action new-window]\nName=New window\n"));
    assert!(text.contains("[Desktop Action profile-0]\nName=Work; dev\nExec=/opt/Aster/aster profile \"Work; dev\"\n"));
    assert!(text.contains(r"Name=Name\n[Entry]"));
    assert!(launcher("/opt/Aster/aster", &[]).contains("Actions=new-window;\n"));
}

#[test]
fn launcher_install_refresh_and_remove_use_only_the_supplied_data_directory() {
    let temp = std::env::temp_dir().join(format!("aster-launcher-test-{}", std::process::id()));
    fs::create_dir(&temp).unwrap();
    let path = temp.join("aster");
    let entry = temp.join(LAUNCHER);
    let icon = temp.join(ICON_PATH);
    let icon_16 = temp.join("icons/hicolor/16x16/apps/aster.png");
    let scalable = temp.join("icons/hicolor/scalable/apps/aster.svg");
    let other_icon = temp.join("icons/hicolor/16x16/apps/another-app.png");
    fs::create_dir_all(other_icon.parent().unwrap()).unwrap();
    fs::write(&other_icon, "another icon").unwrap();
    assert!(!update_launcher(&temp, &path, &[], None).unwrap());
    assert!(!entry.exists());
    assert!(update_launcher(&temp, &path, &["Old".into()], Some(true)).unwrap());
    assert_eq!(fs::read(&icon).unwrap(), ICON);
    assert!(fs::read(&icon_16).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(fs::read_to_string(&scalable).unwrap().contains("<svg"));
    assert!(fs::read_to_string(&entry).unwrap().contains("Name=Old"));
    fs::write(&icon, "old Aster icon").unwrap();
    fs::remove_file(&icon_16).unwrap();
    assert!(update_launcher(&temp, &path, &["New".into()], None).unwrap());
    assert_eq!(fs::read(&icon).unwrap(), ICON);
    assert!(icon_16.is_file());
    assert!(fs::read_to_string(&entry).unwrap().contains("Name=New"));
    assert!(!update_launcher(&temp, &path, &[], Some(false)).unwrap());
    assert!(!entry.exists());
    assert!(!icon.exists());
    assert!(!icon_16.exists());
    assert!(!scalable.exists());
    assert_eq!(fs::read_to_string(&other_icon).unwrap(), "another icon");
    fs::write(&entry, "custom launcher").unwrap();
    fs::write(&icon, "custom logo").unwrap();
    assert!(!update_launcher(&temp, &path, &[], None).unwrap());
    assert!(update_launcher(&temp, &path, &[], Some(true)).is_err());
    assert!(!update_launcher(&temp, &path, &[], Some(false)).unwrap());
    assert_eq!(fs::read_to_string(&entry).unwrap(), "custom launcher");
    assert_eq!(fs::read_to_string(&icon).unwrap(), "custom logo");
    fs::remove_dir_all(&temp).unwrap();
}

#[test]
fn desktop_links_pass_one_url_only_to_the_main_entry() {
    let text = launcher("/opt/Aster Suite/aster", &["Lab".into()]);
    assert!(text.contains("Exec=\"/opt/Aster Suite/aster\" %u\nMimeType=x-scheme-handler/aster;\n"));
    assert_eq!(text.matches("%u").count(), 1);
    let text = url_launcher(&std::env::current_exe().unwrap()).unwrap();
    assert!(text.contains(" %u\nMimeType=x-scheme-handler/aster;\nNoDisplay=true\n"));
    assert!(text.contains(URL_ONLY));
}

#[test]
fn disabling_links_preserves_other_handlers_and_sections() {
    let other = "[Added Associations]\nx-scheme-handler/aster=aster.desktop;\n";
    let defaults = "[Default Applications]\ntext/plain=unrelated.desktop;\n";
    let original = format!("{other}{defaults}{HANDLER}=aster.desktop;fallback.desktop;\n");
    assert_eq!(without_handler(&original), format!("{other}{defaults}{HANDLER}=fallback.desktop;\n"));
    assert_eq!(without_handler(&format!("{defaults}{HANDLER}=aster.desktop\n")), defaults);
}

#[test]
fn silent_bus_does_not_block_the_next_update() {
    use std::time::Duration;
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let stalled = bus_call::<()>(Duration::ZERO, std::future::pending()).await;
        assert_eq!(stalled.unwrap_err().kind(), ErrorKind::TimedOut);
        assert!(bus_call(Duration::ZERO, async { Ok(()) }).await.is_ok());
    });
}

#[test]
fn replacing_a_capture_preserves_neighbors_and_cleans_failed_staging() {
    let dir = std::env::temp_dir().join(format!("aster-replace-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("shot.png");
    let neighbor = path.with_extension("tmp");
    fs::write(&neighbor, b"keep").unwrap();
    std::os::unix::fs::symlink(&neighbor, &path).unwrap();
    replace(&path, b"new").unwrap();
    assert_eq!(fs::read(&neighbor).unwrap(), b"keep");
    assert_eq!(fs::read(&path).unwrap(), b"new");
    let blocked = dir.join("blocked");
    fs::create_dir(&blocked).unwrap();
    assert!(replace(&blocked, b"fail").is_err());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
    fs::remove_dir_all(dir).unwrap();
}
