use super::*;
use crate::prerequisite::prerequisite;

#[test]
fn failed_observer_setup_stops_dispatch_immediately() {
    assert!(!initialize(false, || unreachable!()));
    let mut replies = [true, false].into_iter();
    assert!(!initialize(true, || replies.next().unwrap()));
    let mut count = 0;
    assert!(initialize(true, || { count += 1; true }));
    assert_eq!(count, 3);
}

#[test]
fn keyboard_context_owns_its_library_until_drop() {
    for _ in 0..2 {
        let Some(lib) = prerequisite(load_library("libxkbcommon.so.0"), "libxkbcommon.so.0") else { return };
        drop(Xkb::new(lib).unwrap());
    }
}

#[test]
fn a_keymap_shared_with_other_readers_reads_whole_on_every_delivery() {
    use std::io::{Read, Seek, Write};
    use std::os::fd::FromRawFd;
    let fd = unsafe { libc::memfd_create(c"keymap".as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0);
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(b"xkb_keymap {};\0").unwrap();
    let size = 15;
    let mut other = file.try_clone().unwrap();
    other.seek(std::io::SeekFrom::Start(4)).unwrap();
    let mut skipped = Vec::new();
    other.read_to_end(&mut skipped).unwrap();
    for delivery in [&file, &other] {
        assert_eq!(keymap_bytes(delivery, size).as_deref(), Some(&b"xkb_keymap {};\0"[..]));
    }
    assert_eq!(keymap_bytes(&file, size + 1), None);
    assert_eq!(keymap_bytes(&file, 0), None);
}
