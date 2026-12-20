use super::*;

#[test]
fn missing_tty_directory_keeps_startup_alive() {
    let root = std::env::temp_dir().join(format!("aster-tty-{}", std::process::id()));
    let class = root.join("tty");
    let devices = root.join("dev");
    std::fs::create_dir(&root).unwrap();
    assert_eq!(scan(&class, &devices).unwrap_err().kind(), io::ErrorKind::NotFound);
    std::fs::create_dir(&class).unwrap();
    std::fs::create_dir(&devices).unwrap();
    for name in ["rfcomm0", "rfcomm1", "tty0"] { std::fs::create_dir(class.join(name)).unwrap(); }
    for name in ["rfcomm1", "tty0"] { std::fs::write(devices.join(name), []).unwrap(); }
    assert_eq!(scan(&class, &devices).unwrap(), [(devices.join("rfcomm1").to_string_lossy().into_owned(), "Bluetooth".into())]);
    assert!(usb_label(&devices).is_none());
    for (key, value) in [("idVendor", "00A1"), ("idProduct", "abcd"), ("product", " "), ("manufacturer", " Device\n")] {
        std::fs::write(devices.join(key), value).unwrap();
    }
    assert_eq!(usb_label(&devices).as_deref(), Some("Device"));
    std::fs::remove_dir_all(root).unwrap();
}
