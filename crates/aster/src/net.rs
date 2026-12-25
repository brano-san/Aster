use aster_core::profile::{InputMode, Stream};
use aster_net::session::{self, Input, Options};
use aster_platform::{Pty, Spawned};
use std::io::{self, Write};
use crate::session_output::Output;

struct Keys(session::InputSender, fn(Vec<u8>) -> Input);

impl Write for Keys {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.send((self.1)(buf.to_vec())).map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Link(session::InputSender, fn(Vec<u8>) -> Input);

impl Pty for Link {
    fn key_sender(&self) -> Option<aster_platform::KeySender> {
        let input = self.0.clone();
        let encode = self.1;
        Some(Box::new(move |bytes| input.send(encode(bytes)).map_err(|_| io::ErrorKind::BrokenPipe.into())))
    }

    fn transfer_writer(&self) -> Option<aster_platform::TransferWriter> {
        let input = self.0.clone();
        Some(std::sync::Arc::new(move |bytes, receipt| input.send(Input::Transfer(bytes, receipt)).map_err(|_| io::ErrorKind::BrokenPipe.into())))
    }

    fn resize(&self, cols: u16, rows: u16) {
        let _ = self.0.send(Input::Resize(cols, rows));
    }

    fn kill(&self) {
        let _ = self.0.send(Input::Close);
    }

    fn pid(&self) -> u32 {
        0
    }
}

fn describe(message: &str) -> String {
    format!("\x1b[31m{}\x1b[0m", aster_core::i18n::ssh_error(message))
}

pub fn connect(spec: &str, cols: u16, rows: u16, term: Option<&str>, stream: Option<&Stream>, connected: impl FnOnce() + Send + 'static) -> Spawned {
    let echo = stream.is_none_or(|s| s.input_mode() == InputMode::Normal);
    let processed = stream.is_some_and(|s| s.input_mode() == InputMode::LineHex || s.newlines_out.is_some());
    let encode: fn(Vec<u8>) -> Input = if processed { Input::Processed } else { Input::Data };
    let address = match aster_proto::address::parse(spec) {
        Ok(address) => address,
        Err(message) => {
            let (output_tx, output) = crossbeam_channel::unbounded();
            let (input, _) = crossbeam_channel::unbounded();
            let (exit_tx, exit) = crossbeam_channel::bounded(1);
            let _ = output_tx.send(format!("{}\r\n", describe(&message)).into_bytes());
            let _ = exit_tx.send(1);
            return spawned(session::Connection { output, input: input.into(), exit }, encode);
        }
    };
    let options = Options { term: term.unwrap_or("xterm-256color").to_owned(), cols, rows, echo };
    spawned(session::open_with(address, options, describe, connected), encode)
}

fn spawned(connection: session::Connection, encode: fn(Vec<u8>) -> Input) -> Spawned {
    let (drained, finished) = crossbeam_channel::bounded::<()>(0);
    let exit = connection.exit;
    Spawned {
        pty: Box::new(Link(connection.input.clone(), encode)),
        reader: Box::new(Output::new(connection.output, Some(drained))),
        writer: Box::new(Keys(connection.input.clone(), encode)),
        raw: Some(Box::new(Keys(connection.input, Input::Raw))),
        wait: Box::new(move || {
            let code = exit.recv().ok();
            let _ = finished.recv();
            code
        }),
    }
}

#[cfg(test)]
#[path = "../test/net.rs"]
mod tests;
