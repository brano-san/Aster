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
