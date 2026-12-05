use super::*;

#[test]
fn project_trust_binds_the_exact_path_and_file_bytes() {
    let dir = std::env::temp_dir().join(format!("aster-project-trust-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&dir).unwrap();
    let commands = dir.join("commands.toml");
    let other = dir.join("other.toml");
    let content = "[[commands]]\nname='build'\ntext='build {{target}}'\n";
    fs::write(&commands, content).unwrap();
    fs::write(&other, content).unwrap();
    let load = |p: &Path, grant: Option<&Identity>| read(p, Some(dir.as_path()), grant).unwrap().unwrap();
    let original = load(&commands, None);
    assert!(!original.trusted);
    assert!(load(&commands, Some(&original.identity)).trusted);
    assert!(load(&commands, None).trusted);
    assert!(!load(&other, Some(&original.identity)).trusted);
    fs::write(&commands, format!("{content}\n")).unwrap();
    assert!(!load(&commands, Some(&original.identity)).trusted);
    fs::remove_dir_all(dir).unwrap();
}
