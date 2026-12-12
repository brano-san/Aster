use super::*;
use std::sync::Arc;

fn local(probe: Foreground) -> Terminal {
    let mut t = Terminal::new(crate::Size::new(80, 8), Default::default(), Arc::new(|_| {}));
    t.set_image_source(|_, _, _| Ok(Vec::new()), probe, Some("desk".into()), true, "shell");
    t.set_image_shell_pid(42);
    t
}

fn allowed(t: &Terminal) -> bool {
    t.image_file_request().and_then(Request::authorize).is_some()
}

#[test]
fn image_file_requires_foreground_child_and_local_host() {
    let mut t = local(|pid| (pid == 42).then(|| (43, "draw".into())));
    assert!(allowed(&t));
    for host in ["localhost", "DESK", "other"] {
        t.feed(format!("\x1b]7;file://{host}/tmp\x07").as_bytes());
        assert_eq!(allowed(&t), host != "other");
    }
    assert!(!allowed(&local(|_| None)));
    assert!(!allowed(&local(|_| Some((44, "SSH.exe".into())))));
    assert!(!allowed(&local(|_| Some((44, "kubectl".into())))));
}

#[test]
fn remote_command_mark_denies_even_with_local_child() {
    for command in ["ssh host", "mosh host", "telnet host", "docker exec -it box sh", "kubectl -n a exec box", "wsl.exe", "/bin/ssh host"] {
        check_process_path(command);
        let mut t = local(|_| Some((44, "wrapper".into())));
        t.feed(format!("\x1b]133;A\x07> \x1b]133;B\x07{command}\r\n\x1b]133;C\x07").as_bytes());
        assert!(!allowed(&t), "{command}");
        t.feed(b"\x1b]133;D;0\x07");
        assert!(allowed(&t));
    }
}

#[test]
fn image_file_policy_changes_take_effect_without_reopening() {
    let mut t = local(|_| panic!());
    t.set_image_source(|_, _, _| Ok(vec![]), |_| panic!(), None, false, "shell");
    t.set_image_shell_pid(42);
    assert!(!allowed(&t));
    t.image_file_transfer = ImageFileTransfer::Always;
    assert!(allowed(&t));
    t.image_file_transfer = ImageFileTransfer::Off;
    assert!(!allowed(&t));
}

fn check_process_path(command: &str) {
    let (program, args) = command.split_once(' ').unwrap_or((command, ""));
    let program = program.rsplit('/').next().unwrap();
    let program = program.trim_end_matches(".exe");
    let path = format!("C:/Program Files/tools/{program}.exe");
    assert!(remote(&path, true));
    assert!(remote(&format!("\"{path}\" {args}"), false));
}
