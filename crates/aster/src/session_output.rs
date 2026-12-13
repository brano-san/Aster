use crossbeam_channel::{Receiver, Sender};
use std::io::{self, Read};

pub(crate) struct Output {
    rx: Receiver<Vec<u8>>,
    buf: Vec<u8>,
    at: usize,
    drained: Option<Sender<()>>,
}

impl Output {
    pub(crate) fn new(rx: Receiver<Vec<u8>>, drained: Option<Sender<()>>) -> Self {
        Self { rx, buf: Vec::new(), at: 0, drained }
    }
}

impl Read for Output {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() { return Ok(0); }
        while self.at >= self.buf.len() {
            match self.rx.recv() {
                Ok(bytes) => {
                    self.buf = bytes;
                    self.at = 0;
                }
                Err(_) => {
                    self.drained = None;
                    return Ok(0);
                }
            }
        }
        let n = out.len().min(self.buf.len() - self.at);
        out[..n].copy_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

#[cfg(test)]
#[path = "../test/session_output.rs"]
mod tests;
