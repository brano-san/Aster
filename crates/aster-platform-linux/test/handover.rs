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
    assert_ne!(unsafe { libc::fcntl(master.as_raw_fd(),libc::F_GETFD) } & libc::FD_CLOEXEC,0);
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
    let fd = receiver.as_raw_fd();
    assert!(restore(&crate::pty_host::endpoint().unwrap(), fd).is_err());
    let alive = unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0;
    if !alive { std::mem::forget(receiver); }
    assert!(alive);
    sender.send(b"x").unwrap();
}
