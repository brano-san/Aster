use super::*;

#[test]
fn remote_hooks_preserve_user_lines_and_are_idempotent() {
    for shell in ["bash", "zsh", "fish"] {
        let (file, block) = hook(&format!("/usr/bin/{shell}\n")).unwrap();
        assert!(!block.contains("source \"$HOME/.bashrc\""));
        assert!(!block.contains("ASTER_ZDOTDIR"));
        assert!(!file.starts_with('/'));
        let base = "custom setup\r\n";
        let (installed, _, _) = edit(base, Some(&block)).unwrap();
        let custom = format!("{installed}other settings\r\n");
        assert_eq!(edit(&custom, Some(&block)).unwrap().0, custom);
        let removed = edit(&custom, None).unwrap().0;
        assert_eq!(removed, format!("{base}other settings\r\n"));
        assert_eq!(edit(&removed, None).unwrap().0, removed);
    }
    assert!(edit(START, None).is_err());
    assert!(edit(END, Some("bad")).is_err());
    assert!(hook("/bin/other").is_err());
}
