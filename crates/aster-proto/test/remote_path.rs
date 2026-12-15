use super::*;

#[test]
fn reserved_device_stems_ignore_case_extensions_and_trailing_spaces() {
    for name in ["Con", "PRN .data", "Aux", "nul.log", "cOnIn$", "CONOUT$.txt", "COM0", "lpT¹", "Com².bin", "LPT³ ", "LPT9"] {
        assert!(device_name(name), "{name}");
    }
    for name in ["", "co", "資料", "CONSOLE", "COM", "LPT", "COM10.png", "LPT12", ".con", "X.CON", "long ordinary file name.txt"] {
        assert!(!device_name(name), "{name}");
    }
}

#[test]
fn remote_paths_keep_root_and_relative_semantics() {
    for (dir, path, ancestor) in [("", "file", "."), (".", "file", "."), ("/", "/file", "/"), ("/資料/", "/資料/file", "/資料")] {
        assert_eq!(join(dir, "file"), path);
        assert_eq!(parent(path), ancestor);
    }
    assert_eq!(parent("/"), "/");
}
