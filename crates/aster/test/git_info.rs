use super::*;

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
