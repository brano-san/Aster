use super::*;

#[test]
fn session_installation_uses_one_line_without_startup_file_edits() {
    for name in ["bash", "zsh", "fish", "unknown"] {
        let line = session_line(name).unwrap();
        assert!(!line.chars().any(char::is_control));
        assert!(line.contains("133;C"));
        assert!(line.contains("133;A"));
        assert!(!line.contains("source \"$HOME"));
        if name == "unknown" { assert!(line.contains("ZSH_VERSION") && line.contains("BASH_VERSION")); }
    }
}
