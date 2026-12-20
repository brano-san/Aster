use super::*;

#[test]
fn reaper_reports_launch_errors_to_the_caller() {
    let result = start_reaped(std::process::Command::new("/dev/null/aster"));
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotADirectory);
}

#[test]
fn connection_uses_one_socket_descriptor() {
    use std::os::fd::AsRawFd;
    let (stream, _peer) = UnixStream::pair().unwrap();
    let path = std::fs::read_link(format!("/proc/self/fd/{}", stream.as_raw_fd())).unwrap();
    let _connection = connection(stream).unwrap();
    let count = std::fs::read_dir("/proc/self/fd").unwrap().flatten()
        .filter_map(|entry| std::fs::read_link(entry.path()).ok())
        .filter(|target| *target == path).count();
    assert_eq!(count, 1);
}

#[test]
fn abort_wakes_shared_stream_reader_and_writer() {
    use std::io::{Read, Write};
    let (stream, _peer) = UnixStream::pair().unwrap();
    stream.set_nonblocking(true).unwrap();
    let mut output = &stream;
    loop {
        match output.write(&[1; 8192]) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            result => assert!(result.unwrap() > 0),
        }
    }
    stream.set_nonblocking(false).unwrap();
    let stream = Arc::new(stream);
    let mut reader = Input(stream.clone(), false);
    let mut writer = Output(stream.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    let started = tx.clone();
    let read = std::thread::spawn(move || {
        started.send(()).unwrap();
        reader.read(&mut [0])
    });
    let write = std::thread::spawn(move || {
        tx.send(()).unwrap();
        writer.write_all(&[1; 8192])
    });
    for _ in 0..2 { rx.recv_timeout(IO_TIMEOUT).unwrap(); }
    abort(&stream);
    assert_eq!(read.join().unwrap().unwrap(), 0);
    assert!(write.join().unwrap().is_err());
}
