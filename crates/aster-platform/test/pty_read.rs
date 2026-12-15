use std::io::{self, Read};

pub fn chunks(mut reader: impl Read, closed: impl Fn(&io::Error) -> bool, mut accept: impl FnMut(&[u8]) -> bool) -> io::Result<()> {
    let mut buffer = [0; 4096];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => if !accept(&buffer[..n]) { return Ok(()); },
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if closed(&error) => return Ok(()),
            Err(error) => return Err(error),
        }
    }
}

pub fn collect(reader: impl Read, closed: impl Fn(&io::Error) -> bool) -> io::Result<Vec<u8>> {
    let mut output = Vec::new();
    chunks(reader, closed, |bytes| {
        output.extend_from_slice(bytes);
        true
    })?;
    Ok(output)
}

#[test]
fn interrupted_collection_retries_and_errors_after_the_marker_are_visible() {
    struct Reader(usize, bool);
    impl Read for Reader {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            self.0 += 1;
            match self.0 {
                1 => out[0] = b'o',
                2 => return Err(io::ErrorKind::Interrupted.into()),
                3 => out[0] = b'k',
                _ if self.1 => return Err(io::ErrorKind::InvalidData.into()),
                _ => return Ok(0),
            }
            Ok(1)
        }
    }
    assert_eq!(collect(Reader(0, false), |_| false).unwrap(), b"ok");
    assert_eq!(collect(Reader(0, true), |_| false).unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert_eq!(collect(Reader(0, true), |e| e.kind() == io::ErrorKind::InvalidData).unwrap(), b"ok");
}
