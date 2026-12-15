use super::{FrameWriter, Writer, DATA, EXIT, KILL};
use super::persistent::{DETACH, PROTECTED_INPUT, RAW_DATA};
use std::io::{self, Write};
use std::sync::mpsc::{channel, sync_channel, Sender, SyncSender};

const DATA_BLOCK: usize = 64 * 1024;

pub(super) fn status(bytes: &[u8]) -> io::Result<u32> {
    bytes.try_into().map(u32::from_le_bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid terminal status frame"))
}

pub(super) fn write_blocks(writer: &mut dyn Write, bytes: &[u8], stopped: impl Fn() -> bool) -> io::Result<()> {
    for chunk in bytes.chunks(DATA_BLOCK) {
        if stopped() { return Ok(()); }
        writer.write_all(chunk)?;
    }
    writer.flush()
}

enum Payload {
    Data(Vec<u8>),
    Size([u8; 4]),
}

impl Payload {
    fn bytes(&self) -> &[u8] {
        match self { Self::Data(bytes) => bytes, Self::Size(bytes) => bytes }
    }
}

struct ClientFrame {
    kind: u8,
    bytes: Payload,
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
                let result = writer.send(kind, bytes.bytes());
                let failed = result.is_err();
                if let Some(reply) = reply { let _ = reply.send(result); }
                if failed { abort(); return; }
                if matches!(kind, DETACH | KILL) { break; }
            }
        })?;
        Ok(Self(commands))
    }

    pub(super) fn resize(&self, kind: u8, cols: u16, rows: u16) -> io::Result<()> {
        let [a,b] = cols.to_le_bytes();
        let [c,d] = rows.to_le_bytes();
        self.0.send(ClientFrame { kind, bytes: Payload::Size([a,b,c,d]), reply: None }).map_err(|_| io::ErrorKind::BrokenPipe.into())
    }

    pub(super) fn send(&self, (kind, bytes): (u8, Vec<u8>)) -> io::Result<()> {
        let (reply, result) = if matches!(kind, DATA | RAW_DATA | PROTECTED_INPUT) {
            let (tx, rx) = sync_channel(1);
            (Some(tx), Some(rx))
        } else { (None, None) };
        self.0.send(ClientFrame { kind, bytes: Payload::Data(bytes), reply }).map_err(|_| io::ErrorKind::BrokenPipe)?;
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
