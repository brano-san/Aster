use super::*;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("aster-profiles-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn profiles_get_stable_ids_and_duplicates_are_rejected() {
    let profiles = parse("Work Hosts", "[[profiles]]\nname = \"Build box\"\nssh = \"me@build\"\n[[profiles]]\nid = \"custom:db\"\nname = \"DB\"\nssh = \"me@db\"\n").unwrap();
    assert_eq!(profiles.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["file:work-hosts:build-box", "custom:db"]);
    assert!(profiles.iter().all(|p| aster_core::builtin_sources::BuiltinSource::of(p) == Some(aster_core::builtin_sources::BuiltinSource::ProfileFiles)));
    assert!(parse("x", "[[profiles]]\nname = \"A\"\n[[profiles]]\nname = \"A\"\n").unwrap_err().contains("duplicate"));
    assert!(parse("x", "[[profiles]\n").is_err());
}

#[test]
fn a_broken_file_keeps_its_last_good_profiles() {
    let dir = temp("broken");
    std::fs::write(dir.join("hosts.toml"), "[[profiles]]\nname = \"One\"\nssh = \"me@one\"\n").unwrap();
    std::fs::write(dir.join("notes.txt"), "ignored").unwrap();
    let mut files = ProfileFiles::default();
    let first = files.load(Some(&dir));
    assert_eq!(first.len(), 1);
    std::fs::write(dir.join("hosts.toml"), "[[profiles]\n").unwrap();
    let second = files.load(Some(&dir));
    assert_eq!(second, first);
    assert_eq!(files.errors.len(), 1);
    assert!(files.errors[0].starts_with("hosts.toml: "));
    std::fs::remove_file(dir.join("hosts.toml")).unwrap();
    assert!(files.load(Some(&dir)).is_empty());
    assert!(files.load(None).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
