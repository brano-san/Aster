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

struct Link(session::InputSender);

impl Pty for Link {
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

pub fn connect(spec: &str, cols: u16, rows: u16, term: Option<&str>, echo: bool, connected: impl FnOnce() + Send + 'static) -> Spawned {
    let address = match aster_proto::address::parse(spec) {
        Ok(address) => address,
        Err(message) => {
            let (output_tx, output) = crossbeam_channel::unbounded();
            let (input, _) = crossbeam_channel::unbounded();
            let (exit_tx, exit) = crossbeam_channel::bounded(1);
            let _ = output_tx.send(format!("{message}\r\n").into_bytes());
            let _ = exit_tx.send(1);
            return spawned(session::Connection { output, input: input.into(), exit });
        }
    };
    let options = Options { term: term.unwrap_or("xterm-256color").to_owned(), cols, rows, echo };
    spawned(session::open_with(address, options, connected))
}

fn spawned(connection: session::Connection) -> Spawned {
    let (drained, finished) = crossbeam_channel::bounded::<()>(0);
    let exit = connection.exit;
    Spawned {
        pty: Box::new(Link(connection.input.clone())),
        reader: Box::new(Output::new(connection.output, Some(drained))),
        writer: Box::new(Keys(connection.input.clone(), Input::Data)),
        raw: Some(Box::new(Keys(connection.input, Input::Raw))),
        wait: Box::new(move || {
            let code = exit.recv().ok();
            let _ = finished.recv();
            code
        }),
    }
}
