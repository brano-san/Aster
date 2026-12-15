use super::{FrameWriter, Writer, DATA, EXIT, KILL};
use super::persistent::{DETACH, PROTECTED_INPUT, RAW_DATA};
use std::io::{self, Write};
use std::sync::mpsc::{channel, sync_channel, Sender, SyncSender};

const DATA_BLOCK: usize = 64 * 1024;

pub(super) fn status(bytes: &[u8]) -> io::Result<u32> {
    bytes.try_into().map(u32::from_le_bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid terminal status frame"))
}

pub(super) fn blocks(bytes: Vec<u8>, mut send: impl FnMut(Vec<u8>) -> io::Result<()>) -> io::Result<()> {
    if bytes.len() <= DATA_BLOCK { return send(bytes); }
    for block in bytes.chunks(DATA_BLOCK) { send(block.to_vec())?; }
    Ok(())
}

struct ClientFrame {
    kind: u8,
    bytes: Vec<u8>,
    reply: Option<SyncSender<io::Result<()>>>,
}

#[derive(Clone)]
pub(super) struct Commands(Sender<ClientFrame>);

impl Commands {
    pub(super) fn start(name: &str, writer: Writer, abort: impl FnOnce() + Send + 'static) -> io::Result<Self> {
        let (commands, incoming) = channel::<ClientFrame>();
        std::thread::Builder::new().name(name.into()).spawn(move || {
            let mut writer = FrameWriter::new(writer);
            for ClientFrame { kind, bytes, reply } in incoming {
                if kind == EXIT { break; }
                let result = writer.send(kind, &bytes);
                let failed = result.is_err();
                if let Some(reply) = reply { let _ = reply.send(result); }
                if failed { abort(); return; }
                if matches!(kind, DETACH | KILL) { break; }
            }
        })?;
        Ok(Self(commands))
    }

    pub(super) fn send(&self, (kind, bytes): (u8, Vec<u8>)) -> io::Result<()> {
        let (reply, result) = if matches!(kind, DATA | RAW_DATA | PROTECTED_INPUT) {
            let (tx, rx) = sync_channel(1);
            (Some(tx), Some(rx))
        } else { (None, None) };
        self.0.send(ClientFrame { kind, bytes, reply }).map_err(|_| io::ErrorKind::BrokenPipe)?;
        if let Some(result) = result { result.recv().map_err(|_| io::ErrorKind::BrokenPipe)??; }
        Ok(())
    }
}

pub(super) struct Keys(pub(super) Commands, pub(super) u8);

impl Write for Keys {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() { return Ok(0); }
        let bytes = &bytes[..bytes.len().min(DATA_BLOCK)];
        self.0.send((self.1, bytes.to_vec()))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

#[cfg(test)]
#[path = "../test/host_client.rs"]
mod tests;
