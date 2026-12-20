use crate::stream::Line;
use crossbeam_channel::{bounded, Sender};
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

const SLOTS: usize = 16;
const MAX_REPLY: usize = 1024 * 1024;

struct Request {
    raw: bool,
    bytes: Vec<u8>,
    complete: Option<Arc<aster_platform::LoginGate>>,
    input: bool,
    receipt: Option<aster_proto::transfer_write::Receipt>,
}

impl Drop for Request {
    fn drop(&mut self) { self.bytes.fill(0); }
}

struct Input {
    queue: Sender<Request>,
    raw: bool,
    buffer: Vec<u8>,
    done: crossbeam_channel::Receiver<(io::Result<()>, Vec<u8>)>,
}

impl Write for Input {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        #[cfg(test)]
        let previous = self.buffer.capacity();
        self.buffer.extend_from_slice(bytes);
        #[cfg(test)]
        if previous != self.buffer.capacity() { tests::GROWTH.set(tests::GROWTH.get() + self.buffer.capacity()); }
        let request = Request { raw: self.raw, complete: None, bytes: std::mem::take(&mut self.buffer), input: true, receipt: None };
        self.queue.send(request).map_err(|_| io::ErrorKind::BrokenPipe)?;
        let (result, buffer) = self.done.recv().map_err(|_| io::ErrorKind::BrokenPipe)?;
        if buffer.capacity() <= 64 * 1024 { self.buffer = buffer; }
        result?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

pub struct Replies(Option<Sender<Request>>);

impl Replies {
    pub fn transfer_writer(&self) -> Option<aster_platform::TransferWriter> {
        let queue = self.0.clone()?;
        Some(Arc::new(move |bytes, receipt| {
            let request = Request { raw: true, complete: None, bytes, input: false, receipt: Some(receipt) };
            queue.send(request).map_err(|_| io::ErrorKind::BrokenPipe.into())
        }))
    }

    pub fn available(&self) -> bool { self.0.is_some() }

    pub fn send(&mut self, bytes: Vec<u8>, complete: Option<Arc<aster_platform::LoginGate>>, failed: impl FnOnce()) {
        if bytes.is_empty() && complete.is_none() { return; }
        let Some(queue) = &self.0 else { return };
        if bytes.len() > MAX_REPLY || queue.try_send(Request { raw: true, bytes, complete, input: false, receipt: None }).is_err() {
            self.0 = None;
            failed();
        }
    }
}

pub fn connect(line: &mut Line, raw: &mut Line, transfer: Option<aster_platform::TransferWriter>, failed: impl FnOnce() + Send + 'static) -> Replies {
    let (queue, tasks) = bounded::<Request>(SLOTS);
    let (keys_done, keys_rx) = bounded(1);
    let (raw_done, raw_rx) = bounded(1);
    #[cfg(test)]
    tests::CHANNELS.set(tests::CHANNELS.get() + 2);
    let keys = line.clone();
    let direct = raw.clone();
    let started = std::thread::Builder::new().name("aster-login-write".into()).spawn(move || {
        for mut request in tasks {
            if let Some(receipt) = request.receipt.take() {
                if receipt.cancelled() {
                    receipt.complete(Err(io::ErrorKind::Interrupted));
                    continue;
                }
                if let Some(send) = &transfer {
                    if send(std::mem::take(&mut request.bytes), receipt).is_err() { break; }
                    continue;
                }
                request.receipt = Some(receipt);
            }
            let target = if request.raw { &direct } else { &keys };
            let result = target.lock().map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe)).and_then(|mut writer| {
                writer.write_all(&request.bytes)?;
                writer.flush()
            });
            if let Some(receipt) = request.receipt.take() {
                receipt.complete(result.as_ref().map(|_| ()).map_err(io::Error::kind));
                if result.is_err() { break; }
                continue;
            }
            if let Some(gate) = request.complete.take().filter(|_| result.is_ok()) { gate.complete(); }
            if request.input {
                let reply = if request.raw { &raw_done } else { &keys_done };
                let stop = result.is_err();
                request.bytes.fill(0);
                request.bytes.clear();
                let _ = reply.send((result, std::mem::take(&mut request.bytes)));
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
    let input = |raw, done| -> Line { Arc::new(Mutex::new(Box::new(Input { queue: queue.clone(), raw, done, buffer: Vec::new() }))) };
    *line = input(false, keys_rx);
    *raw = input(true, raw_rx);
    Replies(Some(queue))
}

#[cfg(test)]
#[path = "../test/login_writer.rs"]
mod tests;
