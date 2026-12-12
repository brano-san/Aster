use super::*;

#[test]
fn remote_paths_keep_root_and_relative_semantics() {
    for (dir, path, ancestor) in [("", "file", "."), (".", "file", "."), ("/", "/file", "/"), ("/資料/", "/資料/file", "/資料")] {
        assert_eq!(join(dir, "file"), path);
        assert_eq!(parent(path), ancestor);
    }
    assert_eq!(parent("/"), "/");
}
