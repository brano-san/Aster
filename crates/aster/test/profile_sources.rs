use super::*;

#[test]
fn stale_discovery_cannot_replace_current_profiles() {
    let row = |id| Profile::new(id, id, "explicit", &[]);
    let mut sources = Sources::new(vec![row("shell")], None);
    sources.serial.push(row("serial"));
    sources.files.push(row("file"));
    sources.containers.push(row("container"));
    let (old, _) = sources.switch(SshClient::Native).unwrap();
    assert!(sources.switch(SshClient::System).is_none());
    let (new, _) = sources.switch(SshClient::Native).unwrap();
    assert!(sources.accept(new, vec![row("remote")]));
    assert!(!sources.accept(old, vec![row("old")]));
    assert_eq!(sources.profiles(), ["shell", "remote", "serial", "file", "container"].map(row));
    assert!(sources.switch(SshClient::System).is_none());
    assert_eq!(sources.profiles(), ["shell", "serial", "file", "container"].map(row));
}
