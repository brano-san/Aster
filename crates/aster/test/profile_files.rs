use super::*;

fn temp(name: &str) -> crate::test_dir::TestDir { crate::test_dir::TestDir::new(name) }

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
}

#[test]
fn refresh_coalesces_focus_events_and_preserves_the_startup_cache() {
    let dir = temp("refresh");
    let path = dir.join("hosts.toml");
    std::fs::write(&path, "[[profiles]]\nname = 'One'\n").unwrap();
    let mut files = ProfileFiles::default();
    let first = files.load(Some(&dir));
    assert_eq!(first.len(), 1);
    std::fs::write(&path, "[[profiles]]\nname = 'Updated'\n").unwrap();
    let (results, rows) = crossbeam_channel::bounded(1);
    let (resume, paused) = crossbeam_channel::bounded(1);
    let refresh = files.start(Some(dir.clone()), move |profiles| {
        results.send(profiles).unwrap();
        let _ = paused.recv();
    }).unwrap();
    let wait = std::time::Duration::from_secs(5);
    refresh.try_send(()).unwrap();
    assert_eq!(rows.recv_timeout(wait).unwrap()[0].name, "Updated");
    refresh.try_send(()).unwrap();
    assert!(refresh.try_send(()).unwrap_err().is_full());
    std::fs::write(&path, "[[profiles]]\nname = 'Two'\n").unwrap();
    resume.send(()).unwrap();
    assert_eq!(rows.recv_timeout(wait).unwrap()[0].name, "Two");
    drop(refresh);
    drop(resume);
}

#[test]
fn incomplete_directory_scan_keeps_last_good_profiles() {
    let dir = temp("incomplete");
    for name in ["a", "b"] {
        std::fs::write(dir.join(format!("{name}.toml")), format!("[[profiles]]\nname = '{name}'\n")).unwrap();
    }
    let mut files = ProfileFiles::default();
    let first = files.load(Some(&dir));
    assert!(!files.update([Ok(dir.join("a.toml")), Err(std::io::ErrorKind::PermissionDenied.into())]));
    assert_eq!(files.profiles(), first);
    let failed = files.load(Some(&dir.join("a.toml")));
    let errors = files.errors.len();
    std::fs::remove_file(dir.join("b.toml")).unwrap();
    assert_eq!(files.load(Some(&dir)).len(), 1);
    std::fs::remove_file(dir.join("a.toml")).unwrap();
    assert!(files.load(Some(&dir)).is_empty());
    assert_eq!(failed, first);
    assert_eq!(errors, 1);
}

#[test]
fn profile_focus_incremental() {
    let dir = temp("incremental");
    let file = |suffix| (0..100).map(|p| format!("[[profiles]]\nname = 'Item {p} {suffix}'\n")).collect::<String>();
    for i in 0..100 { std::fs::write(dir.join(format!("{i}.toml")), file("A")).unwrap(); }
    let mut files = ProfileFiles::default();
    assert_eq!(files.load(Some(&dir)).len(), 10_000);
    files.reads = 0;
    files.parses = 0;
    let mut published = 0;
    let path = dir.join("0.toml");
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    for i in 0..10 {
        if i == 5 {
            std::fs::write(&path, file("B")).unwrap();
            std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_modified(modified).unwrap();
        }
        if let Some(profiles) = files.refresh(Some(&dir)) {
            assert_eq!(profiles.len(), 10_000);
            assert_eq!(profiles[0].name, if i < 5 { "Item 0 A" } else { "Item 0 B" });
            published += 1;
        }
    }
    println!("focus_reads={} parses={} published={} profile_copy_bytes={}", files.reads, files.parses, published, published * 10000 * size_of::<Profile>());
    assert_eq!((files.parses, published), (1, 1));
}

#[test]
fn same_label_keeps_both_roots() {
    let label = format!("same-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let first = temp(&label);
    assert!(first.starts_with(std::env::temp_dir().canonicalize().unwrap()));
    std::fs::write(first.join("owner"), b"one").unwrap();
    let second = temp(&label);
    assert_ne!(first.as_path(), second.as_path());
    let path = second.to_path_buf();
    drop(second);
    assert!(!path.exists());
    assert_eq!(std::fs::read(first.join("owner")).unwrap(), b"one");
}
