use crate::stream::Line;
use crossbeam_channel::{bounded, Sender};
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

const SLOTS: usize = 16;
const MAX_REPLY: usize = 1024 * 1024;

struct Request {
    raw: bool,
    bytes: Vec<u8>,
    result: Option<Sender<io::Result<()>>>,
}

struct Input {
    queue: Sender<Request>,
    raw: bool,
}

impl Write for Input {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let (result, done) = bounded(1);
        let request = Request { raw: self.raw, bytes: bytes.to_vec(), result: Some(result) };
        self.queue.send(request).map_err(|_| io::ErrorKind::BrokenPipe)?;
        done.recv().map_err(|_| io::ErrorKind::BrokenPipe)??;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

pub struct Replies(Option<Sender<Request>>);

impl Replies {
    pub fn available(&self) -> bool { self.0.is_some() }

    pub fn send(&mut self, bytes: Vec<u8>, failed: impl FnOnce()) {
        if bytes.is_empty() { return; }
        let Some(queue) = &self.0 else { return };
        if bytes.len() > MAX_REPLY || queue.try_send(Request { raw: true, bytes, result: None }).is_err() {
            self.0 = None;
            failed();
        }
    }
}

pub fn connect(line: &mut Line, raw: &mut Line, failed: impl FnOnce() + Send + 'static) -> Replies {
    let (queue, tasks) = bounded::<Request>(SLOTS);
    let keys = line.clone();
    let direct = raw.clone();
    let started = std::thread::Builder::new().name("aster-login-write".into()).spawn(move || {
        for request in tasks {
            let target = if request.raw { &direct } else { &keys };
            let result = target.lock().map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe)).and_then(|mut writer| {
                writer.write_all(&request.bytes)?;
                writer.flush()
            });
            if let Some(reply) = request.result {
                let stop = result.is_err();
                let _ = reply.send(result);
                if stop { break; }
            } else if result.is_err() {
                failed();
                break;
            }
        }
    });
    if let Err(error) = started {
        tracing::error!("login writer: {error}");
        return Replies(None);
    }
    let input = |raw| -> Line { Arc::new(Mutex::new(Box::new(Input { queue: queue.clone(), raw }))) };
    *line = input(false);
    *raw = input(true);
    Replies(Some(queue))
}

#[cfg(test)]
#[path = "../test/login_writer.rs"]
mod tests;
