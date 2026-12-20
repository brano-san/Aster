use aster_platform::child_pipe::Pipe;
use std::io::{self, PipeReader, Read};
use std::os::fd::AsFd;
use crate::poll::{nonblocking, poll};
use std::os::unix::net::UnixStream;

struct Input {
    reader: PipeReader,
    stop: UnixStream,
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() { return Ok(0); }
        let [_, stopped] = poll([(self.reader.as_fd(), libc::POLLIN), (self.stop.as_fd(), libc::POLLIN)], -1)?;
        if stopped != 0 { return Ok(0); }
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

struct Output {
    writer: io::PipeWriter,
    stop: UnixStream,
}

impl io::Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() { return Ok(0); }
        loop {
            let [_, stopped] = poll([(self.writer.as_fd(), libc::POLLOUT), (self.stop.as_fd(), libc::POLLIN)], -1)?;
            if stopped != 0 { return Err(io::ErrorKind::BrokenPipe.into()); }
            match self.writer.write(bytes) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                result => return result,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

pub fn sink(writer: io::PipeWriter) -> io::Result<aster_platform::child_pipe::Sink> {
    nonblocking(&writer)?;
    let (wake, stop) = UnixStream::pair()?;
    Ok(aster_platform::child_pipe::Sink {
        output: Box::new(Output { writer, stop }),
        interrupt: Box::new(move |_| { let _ = wake.shutdown(std::net::Shutdown::Write); }),
    })
}

#[cfg(test)]
#[path = "../test/child_pipe.rs"]
mod tests;
