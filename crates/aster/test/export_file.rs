use super::*;
use crate::test_dir::TestDir;
use std::io::Write;

#[test]
fn repeated_names_keep_every_earlier_file() {
    let dir = TestDir::new("export-names");
    let exports = dir.join("exports");
    let save = |name: &str, text: &str| create(&exports, name, |file| file.write_all(text.as_bytes())).unwrap();
    let first = save("command-5.md", "one");
    std::fs::write(&first, "edited").unwrap();
    let second = save("command-5.md", "two");
    let third = save("command-5.md", "three");
    assert_eq!([&first, &second, &third].map(|p| std::fs::read_to_string(p).unwrap()), ["edited", "two", "three"]);
    assert_eq!([&first, &second, &third].map(|p| p.file_name().unwrap().to_str().unwrap()), ["command-5.md", "command-5-2.md", "command-5-3.md"]);
    assert_eq!(save("plain", "a").file_name().unwrap(), "plain");
    assert_eq!(save("plain", "b").file_name().unwrap(), "plain-2");
}

#[test]
fn an_unfinished_file_never_has_the_final_name() {
    let dir = TestDir::new("export-partial");
    let names = || std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
    let path = create(&dir, "buffer.txt", |file| {
        file.write_all(b"first half")?;
        assert_eq!(names(), ["buffer.txt.part"]);
        file.write_all(b", second half")
    }).unwrap();
    assert_eq!(names(), ["buffer.txt"]);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "first half, second half");
}

#[test]
fn a_failed_write_leaves_nothing_behind() {
    let dir = TestDir::new("export-failed-write");
    std::fs::write(dir.join("buffer.txt"), "earlier").unwrap();
    let error = create(&dir, "buffer.txt", |file| {
        file.write_all(b"partial")?;
        Err(io::ErrorKind::StorageFull.into())
    }).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::StorageFull);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    assert_eq!(std::fs::read_to_string(dir.join("buffer.txt")).unwrap(), "earlier");
}
