use super::*;
use std::io::{Read,Write};

#[test]
fn a_transferred_master_keeps_the_same_child_size_and_exit_status() {
    let request = aster_platform::SpawnRequest {
        command: "/bin/sh".into(),
        args: vec!["-c".into(),"read answer; stty size; printf 'reply-%s' \"$answer\"; exit 17".into()],
        cols: 80, rows: 24, ..Default::default()
    };
    let original = crate::pty::spawn(&request).unwrap();
    let pid = original.pty.pid();
    let (sender,receiver) = UnixDatagram::pair().unwrap();
    send_files(&sender,&[original.pty.handover_master().unwrap()]).unwrap();
    drop(original);
    let mut files = receive_files(&receiver).unwrap();
    assert_eq!(files.len(),1);
    let master = files.pop().unwrap();
    let flags = unsafe { libc::fcntl(master.as_raw_fd(), libc::F_GETFD) };
    assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0);
    let mut recovered = crate::pty::adopt(master,pid,"").unwrap();
    assert_eq!(recovered.pty.pid(),pid);
    recovered.pty.resize(91,37);
    recovered.writer.write_all(b"continued\n").unwrap();
    assert_eq!((recovered.wait)(),Some(17));
    let mut output = Vec::new();
    let mut buffer = [0;1024];
    while let Ok(n) = recovered.reader.read(&mut buffer) {
        if n == 0 { break; }
        output.extend_from_slice(&buffer[..n]);
    }
    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("37 91") && text.contains("reply-continued"),"{text}");
}

#[test]
fn an_unversioned_datagram_cannot_supply_a_transfer() {
    let (sender,receiver) = UnixDatagram::pair().unwrap();
    sender.send(&[PROTOCOL_VERSION.wrapping_add(1)]).unwrap();
    assert_eq!(receive_files(&receiver).unwrap_err().kind(),io::ErrorKind::InvalidData);
}

#[test]
fn one_failed_adoption_keeps_other_results() {
    let outcomes = [Ok(3), Err(io::Error::from(io::ErrorKind::InvalidData)), Ok(5)];
    let kept: Vec<_> = outcomes.into_iter().enumerate().filter_map(|(id,result)| adopted(id as u64,result)).collect();
    assert_eq!(kept,[3,5]);
}

#[test]
fn a_missing_upgrade_binary_uses_the_error_backoff() {
    let now = Instant::now();
    let mut upgrade = Upgrade { path: PathBuf::from("/dev/null/missing"), old:(0,0,0), next_check:now };
    assert!(upgrade.replacement(now).is_err());
    assert_eq!(upgrade.next_check, now + Duration::from_secs(30));
    assert!(upgrade.replacement(now + Duration::from_secs(3)).unwrap().is_none());
}

#[test]
fn rejected_transfer_does_not_consume_a_live_socket() {
    let (sender, receiver) = UnixDatagram::pair().unwrap();
    assert!(restore(&crate::pty_host::endpoint().unwrap(), receiver.as_fd()).is_err());
    sender.send(b"x").unwrap();
    let mut byte = [0];
    assert_eq!(receiver.recv(&mut byte).unwrap(), 1);
    assert_eq!(byte, *b"x");
}

#[test]
fn invalid_startup_metadata_does_not_orphan_adopted_child() {
    let mut shells = Vec::new();
    for (code, startup) in [(17, "/invalid/startup"), (23, "")] {
        let request = aster_platform::SpawnRequest {
            command: "/bin/sh".into(), args: vec!["-c".into(), format!("read answer; exit {code}")],
            cols: 80, rows: 24, ..Default::default()
        };
        let original = crate::pty::spawn(&request).unwrap();
        let pid = original.pty.pid();
        let master = original.pty.handover_master().unwrap();
        drop(original);
        let mut shell = crate::pty::adopt(master, pid, startup).unwrap();
        assert!(shell.pty.handover_startup().is_none());
        shell.writer.write_all(b"done\n").unwrap();
        shells.push((pid, code, shell));
    }
    for (pid, code, shell) in shells {
        assert_eq!((shell.wait)(), Some(code));
        assert_eq!(unsafe { libc::waitpid(pid as i32, std::ptr::null_mut(), libc::WNOHANG) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ECHILD));
    }
}

#[test]
fn successful_handover_releases_inherited_socket() {
    use std::os::unix::fs::DirBuilderExt;
    let exe = std::env::current_exe().unwrap();
    let test = "handover::tests::successful_handover_releases_inherited_socket";
    let mut command = std::process::Command::new(exe);
    command.args(["--exact", test]);
    let Ok(stage) = std::env::var("ASTER_TEST_TRANSFER_STAGE") else {
        let dir = std::env::temp_dir().join(format!("aster-fd-test-{}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let result = command.env("XDG_RUNTIME_DIR", &dir).env("ASTER_TEST_TRANSFER_STAGE", "start").status().unwrap();
        std::fs::remove_file(dir.join("aster/pty.lock")).unwrap();
        std::fs::remove_dir(dir.join("aster")).unwrap();
        std::fs::remove_dir(dir).unwrap();
        assert!(result.success());
        return;
    };
    let endpoint = crate::pty_host::endpoint().unwrap();
    if stage == "start" {
        let listener = crate::pty_host::listen(&endpoint).unwrap();
        let bundle = Bundle { next: 1, token: "a".repeat(64), sessions: Vec::new() };
        let socket = transfer_socket(&*listener, bundle, Vec::new()).unwrap();
        let fd = socket.as_raw_fd();
        assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) }, 0);
        panic!("{}", command.env("ASTER_TEST_TRANSFER_STAGE", fd.to_string()).exec());
    }
    let fd = stage.parse().unwrap();
    let path = format!("/proc/self/fd/{fd}");
    let before = std::fs::read_link(&path).unwrap();
    let mut restored = unsafe { restore_inherited(&endpoint, fd) }.unwrap();
    assert_ne!(std::fs::read_link(&path).ok(), Some(before));
    let _peer = std::os::unix::net::UnixStream::connect(&endpoint).unwrap();
    assert!(restored.listener.accept(Duration::from_secs(2)).unwrap().is_some());
}

#[test]
fn borrowed_transfer_keeps_original_socket() {
    let (sender, receiver) = UnixDatagram::pair().unwrap();
    let flags = unsafe { libc::fcntl(receiver.as_raw_fd(), libc::F_GETFD) };
    assert!(flags >= 0);
    sender.send(&[PROTOCOL_VERSION]).unwrap();
    assert!(restore(&crate::pty_host::endpoint().unwrap(), receiver.as_fd()).is_err());
    assert_eq!(unsafe { libc::fcntl(receiver.as_raw_fd(), libc::F_GETFD) }, flags);
    receiver.set_nonblocking(true).unwrap();
    assert_eq!(receiver.recv(&mut [0]).unwrap_err().kind(), io::ErrorKind::WouldBlock);
}

#[test]
fn rejected_inherited_transfer_releases_socket() {
    use std::os::fd::IntoRawFd;
    let (_sender, receiver) = UnixDatagram::pair().unwrap();
    let fd = receiver.into_raw_fd();
    let path = format!("/proc/self/fd/{fd}");
    let target = std::fs::read_link(&path).unwrap();
    assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) }, 0);
    assert!(unsafe { restore_inherited("invalid", fd) }.is_err());
    assert_ne!(std::fs::read_link(path).ok(), Some(target));
}
