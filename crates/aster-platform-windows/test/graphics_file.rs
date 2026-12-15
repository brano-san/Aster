use super::*;
use std::io::Write;

#[test]
fn restricted_image_handle_reads_and_deletes_only_marked_temporary_files() {
    let path = std::env::temp_dir().join(format!("tty-graphics-protocol-aster-{}-{}.rgb", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let mut file = OpenOptions::new().create_new(true).write(true).open(&path).unwrap();
    file.write_all(&[1,2,3]).unwrap();
    drop(file);
    assert!(load(&path, true, 2).is_err());
    assert_eq!(load(&path, false, 3).unwrap(), [1,2,3]);
    assert_eq!(load(&path, true, 3).unwrap(), [1,2,3]);
    assert!(!path.exists());
    assert!(!drive_path(Path::new(r"\\server\share\frame")));
    assert!(!drive_path(Path::new(r"C:\test\NUL.png")));
}

#[test]
fn ordinary_port_prefixes_load_without_accepting_devices_or_streams() {
    for name in ["COM1.txt", "com0", "LPT²", "LPT³.jpg", "COM¹ .png", "NUL", "CONOUT$", "CONIN$.txt", "file:stream"] {
        assert!(!drive_path(&Path::new(r"C:\images").join(name)), "{name}");
    }
    let dir = std::env::temp_dir().join(format!("aster-image-paths-{}", std::process::id())).join("Coma");
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["comp.png", "lpta.jpg", "com11.rgb"] {
        let path = dir.join(name);
        std::fs::write(&path, [1, 2, 3]).unwrap();
        assert_eq!(load(&path, false, 3).unwrap(), [1, 2, 3]);
        assert!(load(&path, true, 3).is_err());
        std::fs::remove_file(path).unwrap();
    }
    std::fs::remove_dir(&dir).unwrap();
    std::fs::remove_dir(dir.parent().unwrap()).unwrap();
}
