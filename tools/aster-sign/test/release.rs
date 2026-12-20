use super::*;
use std::fs;

#[test]
fn release_retry_preserves_published_bytes() {
    let dir = std::env::temp_dir().join(format!("aster-release-{}", std::process::id()));
    let published = dir.join("published");
    fs::create_dir_all(&published).unwrap();
    let name = "aster-2-x86_64-windows.zip";
    for file in [name, "aster-2-x86_64-linux.tar.gz", "aster-2-x86_64-windows-setup.exe"] {
        fs::write(dir.join(file), "old").unwrap();
        fs::write(published.join(file), "old").unwrap();
    }
    bundle("2", &dir, Some(&published)).unwrap();
    fs::write(dir.join(name), "new").unwrap();
    assert!(bundle("2", &dir, Some(&published)).is_err());
    assert!(history("{}", &b""[..], 1).is_err());
    assert_eq!(fs::read(published.join(name)).unwrap(), b"old");
    fs::remove_file(dir.join(name)).unwrap();
    assert!(bundle("2", &dir, None).is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn history_fits_client_description_limit() {
    let entry = r#"{"version":"1","notes":"Первая строка\nВторая"}"#;
    let input = format!("{entry}\n{entry}\n");
    let expected = format!("{{\"history\":[{entry}]}}\n");
    assert_eq!(history("{}", input.as_bytes(), expected.len()).unwrap(), expected);
    assert_eq!(history("{}", input.as_bytes(), expected.len() - 1).unwrap(), "{\"history\":[]}\n");
    assert!(history("{}", input.as_bytes(), 3).is_err());
}
