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
    assert_eq!(hook("/bin/other"), Err(Error::Unsupported));
    assert_eq!(edit(START, None), Err(Error::Incomplete));
}

#[test]
fn startup_update_uses_exact_reads_and_physical_directories() {
    for size in [0, 3] {
        let script = update_script(".bashrc", true, size, 4);
        assert!(script.contains(&format!("dd bs=1 count={size} 2>/dev/null")));
        assert!(script.contains("cd -P") && script.contains("pwd -P"));
        assert!(script.contains("cmp -s \"$w/before\" \"$f\" || exit 3"));
        assert!(!script.contains("head -c") && !script.contains("realpath"));
    }
}


#[test]
fn bash_mark_registration_is_inside_an_interactive_load_once_guard() {
    let (_, block) = hook("bash").unwrap();
    let guard = block.find("if [[ $- == *i* && -z ${ASTER_SHELL_INTEGRATION-} ]]").unwrap();
    let flag = block.find("ASTER_SHELL_INTEGRATION=1").unwrap();
    let prompt = block.find("PS0=").unwrap();
    assert!(guard < flag && flag < prompt);
    assert!(block.ends_with("fi\n# <<< aster <<<\n"));
}


#[test]
fn optional_disk_query_cannot_discard_previous_session_info() {
    assert!(SESSION_INFO.ends_with("df -h . 2>/dev/null; exit 0'"));
}
