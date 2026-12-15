use aster_platform::child_pipe::Pipe;
use std::io::{self, PipeReader, Read};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

struct Input {
    reader: PipeReader,
    stop: UnixStream,
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() { return Ok(0); }
        let mut fds = [self.reader.as_raw_fd(), self.stop.as_raw_fd()].map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 { return Err(io::Error::last_os_error()); }
        if fds[1].revents != 0 { return Ok(0); }
        self.reader.read(buf)
    }
}

pub fn open(reader: PipeReader) -> io::Result<Pipe> {
    let (wake, stop) = UnixStream::pair()?;
    Ok(Pipe {
        input: Box::new(Input { reader, stop }),
        interrupt: Box::new(move |_| { let _ = wake.shutdown(std::net::Shutdown::Write); }),
    })
}
