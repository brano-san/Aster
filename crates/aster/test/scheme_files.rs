use super::*;
use std::cell::Cell;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("aster-schemes-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn an_empty_schemes_folder_is_created_and_opened() {
    let dir = temp("empty");
    let opened = Cell::new(false);
    assert!(read(Vec::new(), Some(&dir), |_| opened.set(true)).is_empty());
    assert!(opened.get() && dir.is_dir());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn files_and_folders_are_read_with_their_names() {
    let dir = temp("files");
    std::fs::create_dir_all(dir.join("more")).unwrap();
    std::fs::write(dir.join("one.Xresources"), "*.foreground: #ffffff").unwrap();
    std::fs::write(dir.join("more").join("two.toml"), "x = 1").unwrap();
    let files = read(vec![dir.join("one.Xresources").display().to_string(), dir.join("more").display().to_string(), dir.join("missing.toml").display().to_string()], None, |_| {});
    assert_eq!(files.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["one.Xresources", "two.toml", "missing.toml"]);
    assert!(files[0].1.is_ok() && files[1].1.is_ok() && files[2].1.is_err());
    let from_folder = read(Vec::new(), Some(&dir), |_| panic!("not empty"));
    assert_eq!(from_folder.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}
