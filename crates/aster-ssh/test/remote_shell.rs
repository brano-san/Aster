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
        assert!(script.contains(&format!("dd bs={} count={} 2>/dev/null <&3", size.max(1), usize::from(size != 0))));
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

#[test]
fn remote_hook_preview_never_installs_an_unreadable_result() {
    let (_, block) = hook("bash").unwrap();
    for newline in ["\n", "\r\n"] {
        let added = block.replace('\n', newline);
        let full = "a".repeat(LIMIT - newline.len()) + newline;
        assert!(matches!(edit(&full, Some(&block)), Err(Error::Limit)));
        let base = "a".repeat(LIMIT - added.len() - newline.len()) + newline;
        let installed = edit(&base, Some(&block)).unwrap().0;
        assert_eq!(installed.len(), LIMIT);
        assert_eq!(edit(&installed, None).unwrap().0, base);
        let legacy = full.clone() + &added;
        assert_eq!(edit(&legacy, None).unwrap().0, full);
    }
}

#[cfg(unix)]
#[test]
fn hook_apply_large() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    for (size, status) in [(0, 0), (32767, 0), (32768, 0), (32769, 0), (LIMIT, 0), (32769, 3), (32768, 1)] {
        let home = crate::test_server::temp_ssh_dir();
        let file = home.join("startup");
        let before = vec![b'a'; size];
        let after = b"new contents\n";
        let initial = if status == 3 { b"external edit".to_vec() } else { before.clone() };
        std::fs::write(&file, &initial).unwrap();
        let script = update_script("startup", true, size, after.len());
        let mut child = Command::new("sh").arg("-c").arg(format!("export HOME=$PWD; {script}")).current_dir(&home)
            .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        for part in before.chunks(997) { input.write_all(part).unwrap(); }
        if status != 1 { input.write_all(after).unwrap(); }
        drop(input);
        let result = child.wait_with_output().unwrap();
        assert_eq!(result.status.code(), Some(status), "{}", String::from_utf8_lossy(&result.stderr));
        assert!(std::fs::read(&file).unwrap().as_slice() == if status != 0 { &initial[..] } else { after });
        assert_eq!(std::fs::read_dir(&home).unwrap().count(), 1);
    }
}

#[test]
fn legacy_hook_without_final_newline_can_be_removed() {
    let (_, block) = hook("bash").unwrap();
    for sep in ["\n", "\r\n"] {
        let prefix = format!("head{sep}");
        let before = prefix.clone() + &"x".repeat(LIMIT - prefix.len());
        let installed = format!("{sep}{}", block.replace('\n', sep));
        let (after, removed, added) = edit(&(before.clone() + &installed), None).unwrap();
        assert!(after == before);
        assert_eq!(removed, installed);
        assert!(added.is_empty());
        assert!(matches!(edit(&before, Some(&block)), Err(Error::Limit)));
        assert!(matches!(edit(&(before + "x" + &installed), None), Err(Error::Limit)));
    }
}
