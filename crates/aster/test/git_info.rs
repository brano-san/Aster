use super::*;
use std::process::Stdio;

#[test]
fn status_output_fixture() {
    if std::env::var_os("ASTER_TEST_STATUS_OUTPUT").is_some() {
        use std::io::Write;
        let mut stdout = std::io::stdout().lock();
        let data = [b'x'; 8192];
        for _ in 0..2048 { stdout.write_all(&data).unwrap(); }
    }
}

#[test]
fn status_keeps_only_the_dirty_bit() {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "git_info::tests::status_output_fixture", "--nocapture"]).env("ASTER_TEST_STATUS_OUTPUT", "1")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let result = status_output::<crate::Native>(command).unwrap();
    assert!(result.status.success());
    eprintln!("status_output_bytes={}", result.stdout.len() * std::mem::size_of::<u8>());
    assert_eq!(result.stdout.len(), 1);
}

#[test]
fn status_empty_and_changed_lines() {
    assert!(dirty(&mut &b" \r\n"[..]).unwrap().is_empty());
    assert_eq!(dirty(&mut &b" M name\n"[..]).unwrap(), b"*");
}

#[test]
fn worktree_output_fixture() {
    if std::env::var_os("ASTER_TEST_WORKTREE_OUTPUT").is_some() {
        use std::io::Write;
        let mut stdout = std::io::stdout().lock();
        let mut stderr = std::io::stderr().lock();
        for _ in 0..1100 { stdout.write_all(&[b'x'; 8192]).unwrap(); }
        stderr.write_all(&[b' '; 16383]).unwrap();
        stderr.write_all("界".repeat(401).as_bytes()).unwrap();
        for _ in 0..2048 { stderr.write_all(&[b'y'; 8192]).unwrap(); }
        std::process::exit(1);
    }
}

#[test]
fn worktree_drains_verbose_output_and_reports_timeout_once() {
    let command = || {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "git_info::tests::worktree_output_fixture", "--nocapture"]).env("ASTER_TEST_WORKTREE_OUTPUT", "1").stdin(Stdio::null());
        command
    };
    assert_eq!(create_worktree::<crate::Native>(command()), Err("界".repeat(400)));
    let timeout = crate::command_output::within(std::time::Duration::ZERO, || false, || create_worktree::<crate::Native>(command()));
    assert_eq!(timeout, Err(aster_core::layout_start::worktree_timeout()));
}

#[test]
fn streamed_diagnostic_matches_trim_then_character_limit() {
    for mut bytes in [vec![b' '; 8191], vec![0xe2, b'x', 0x80], vec![b' '; 16500]] {
        for suffix in ["　界 🌿  ", &format!("a{}z", " ".repeat(500)), &format!("a{}", " ".repeat(500))] {
            let at = bytes.len();
            bytes.extend_from_slice(suffix.as_bytes());
            let expected: String = String::from_utf8_lossy(&bytes).trim().chars().take(400).collect();
            assert_eq!(diagnostic(&mut &bytes[..]).unwrap(), expected.as_bytes());
            bytes.truncate(at);
        }
    }
}
