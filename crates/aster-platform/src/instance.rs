use std::io::{self, ErrorKind, Read, Write};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

const LIMIT: usize = 1 << 20;

#[derive(Default)]
pub struct Workers(std::sync::Arc<std::sync::atomic::AtomicUsize>);

pub struct Slot(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Workers {
    pub fn acquire(&self) -> Option<Slot> {
        use std::sync::atomic::Ordering;
        self.0.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < 8).then_some(n + 1)).ok()?;
        Some(Slot(self.0.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) { self.0.fetch_sub(1, std::sync::atomic::Ordering::Release); }
}

pub struct Query {
    pub request: String,
    pub reply: Sender<Result<String, String>>,
}

pub fn write_request(writer: &mut impl Write, text: &str) -> io::Result<()> {
    if text.len() > LIMIT { return Err(io::Error::new(ErrorKind::InvalidInput, "instance request too long")); }
    writer.write_all(&[0])?;
    writer.write_all(&(text.len() as u32).to_le_bytes())?;
    writer.write_all(text.as_bytes())?;
    writer.flush()
}

pub fn read_reply(reader: &mut impl Read) -> io::Result<String> {
    let mut header = [0; 9];
    reader.read_exact(&mut header)?;
    let length = u64::from_le_bytes(header[1..].try_into().unwrap());
    let mut text = String::new();
    reader.take(length).read_to_string(&mut text)?;
    if text.len() as u64 != length { return Err(io::Error::from(ErrorKind::UnexpectedEof)); }
    match header[0] {
        0 => Ok(text),
        1 => Err(io::Error::other(text)),
        _ => Err(io::Error::new(ErrorKind::InvalidData, "invalid instance reply")),
    }
}

pub fn receive(mut stream: impl Read + Write, commands: &Sender<String>, queries: Option<&Sender<Query>>, wake: &dyn Fn()) -> io::Result<()> {
    let mut first = [0];
    if stream.read(&mut first)? == 0 { return Ok(()); }
    if first[0] != 0 {
        let mut bytes = first.to_vec();
        stream.take(LIMIT as u64).read_to_end(&mut bytes)?;
        if bytes.len() > LIMIT { return Err(io::Error::new(ErrorKind::InvalidData, "instance request too long")); }
        let text = String::from_utf8(bytes).map_err(io::Error::other)?;
        commands.send(text).map_err(io::Error::other)?;
        wake();
        return Ok(());
    }
    let Some(queries) = queries else { return Ok(()) };
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > LIMIT { return Err(io::Error::new(ErrorKind::InvalidData, "instance request too long")); }
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes)?;
    let request = String::from_utf8(bytes).map_err(io::Error::other)?;
    let (reply, result) = mpsc::channel();
    queries.send(Query { request, reply }).map_err(io::Error::other)?;
    wake();
    let result = result.recv_timeout(Duration::from_secs(30)).map_err(io::Error::other)?;
    let status = result.is_err() as u8;
    let text = result.unwrap_or_else(|error| error);
    stream.write_all(&[status])?;
    stream.write_all(&(text.len() as u64).to_le_bytes())?;
    stream.write_all(text.as_bytes())?;
    stream.flush()
}

#[cfg(test)]
#[path = "../test/instance.rs"]
mod tests;
