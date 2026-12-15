use super::*;
use std::cell::Cell;

#[test]
fn an_empty_schemes_folder_is_created_and_opened() {
    let owner = crate::test_dir::TestDir::new("empty");
    let dir = owner.join("schemes");
    let opened = Cell::new(false);
    assert!(read(Vec::new(), Some(&dir), |_| opened.set(true)).is_empty());
    assert!(opened.get() && dir.is_dir());
}

#[test]
fn files_and_folders_are_read_with_their_names() {
    let owner = crate::test_dir::TestDir::new("files");
    let dir = owner.join("schemes");
    std::fs::create_dir_all(dir.join("more")).unwrap();
    std::fs::write(dir.join("one.Xresources"), "*.foreground: #ffffff").unwrap();
    std::fs::write(dir.join("more").join("two.toml"), "x = 1").unwrap();
    let files = read(vec![dir.join("one.Xresources").display().to_string(), dir.join("more").display().to_string(), dir.join("missing.toml").display().to_string()], None, |_| {});
    assert_eq!(files.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["one.Xresources", "two.toml", "missing.toml"]);
    assert!(files[0].1.is_ok() && files[1].1.is_ok() && files[2].1.is_err());
    let from_folder = read(Vec::new(), Some(&dir), |_| panic!("not empty"));
    assert_eq!(from_folder.len(), 1);
}

#[test]
fn import_caps_combined_payload_and_reports_each_refusal() {
    let owner = crate::test_dir::TestDir::new("batch");
    let file = owner.join("one.toml");
    std::fs::write(&file, vec![b' '; MAX_BYTES as usize]).unwrap();
    let mut paths = vec![file.display().to_string(); 18];
    let small = owner.join("short.toml");
    std::fs::write(&small, "x = 1").unwrap();
    paths.insert(0, small.display().to_string());
    paths.push(small.display().to_string());
    let files = read(paths, None, |_| unreachable!());
    let bytes = files.iter().filter_map(|(_, text)| text.as_ref().ok()).map(String::len).sum::<usize>();
    eprintln!("WIRE schemes retained={bytes}");
    assert_eq!(files.len(), 20);
    assert_eq!(bytes, 15 * MAX_BYTES as usize + 10);
    assert!(files[16..19].iter().all(|(_, text)| text.is_err()));
    assert_eq!(files.last().unwrap().1.as_deref(), Ok("x = 1"));
}
