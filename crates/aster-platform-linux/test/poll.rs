use super::*;

#[test]
fn nonblocking_preserves_status_flags() {
    let (_, writer) = io::pipe().unwrap();
    let flags = || unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_GETFL) };
    let before = flags();
    assert!(before >= 0);
    nonblocking(&writer).unwrap();
    assert_eq!(flags(), before | libc::O_NONBLOCK);
}
