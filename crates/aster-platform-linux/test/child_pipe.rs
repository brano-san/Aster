use super::*;
use std::io::Write;

#[test]
fn stop_wins_over_ready_pipe() {
    let (reader, mut writer) = io::pipe().unwrap();
    let (mut wake, stop) = UnixStream::pair().unwrap();
    writer.write_all(b"data").unwrap();
    wake.write_all(b"x").unwrap();
    let mut input = Input { reader, stop };
    assert_eq!(input.read(&mut [0]).unwrap(), 0);
    let mut data = [0; 4];
    input.reader.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"data");
}
