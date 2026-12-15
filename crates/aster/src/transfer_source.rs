use aster_core::transfer_message::TransferMessage as Message;
use aster_zmodem::send::{SendFile, Source};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

pub const FILE_BLOCK: usize = 64 * 1024;

#[cfg(test)]
use tests::Handle;
#[cfg(not(test))]
use std::fs::File as Handle;

struct Pending {
    path: std::path::PathBuf,
    stamp: Stamp,
}

#[derive(PartialEq)]
struct Stamp {
    identity: (u64, u64),
    size: u64,
    modified: std::time::SystemTime,
}

impl Stamp {
    fn read(file: &Handle) -> io::Result<Self> {
        use aster_platform::Platform;
        let meta = file.metadata()?;
        if !meta.is_file() { return Err(io::ErrorKind::InvalidInput.into()); }
        Ok(Self { identity: crate::Native::file_id(file)?, size: meta.len(), modified: meta.modified()? })
    }
}

type Active = Option<(usize, Handle)>;

trait Access {
    type Stream: Read + Seek;
    fn stream<'a>(&'a mut self, id: usize, active: &'a mut Active, position: &mut u64) -> io::Result<&'a mut Self::Stream>;
}

impl Access for Pending {
    type Stream = Handle;

    fn stream<'a>(&'a mut self, id: usize, active: &'a mut Active, position: &mut u64) -> io::Result<&'a mut Handle> {
        if active.as_ref().is_none_or(|(current, _)| *current != id) {
            *active = None;
            if !self.path.metadata()?.is_file() { return Err(io::ErrorKind::InvalidInput.into()); }
            let file = Handle::open(&self.path)?;
            if Stamp::read(&file)? != self.stamp { return Err(io::ErrorKind::InvalidData.into()); }
            *active = Some((id, file));
            *position = 0;
        }
        Ok(&mut active.as_mut().unwrap().1)
    }
}

struct LocalFile<F> {
    file: F,
    position: u64,
    len: u64,
    id: usize,
    window: Arc<Mutex<ReadWindow>>,
}

#[derive(Default)]
pub struct ReadWindow {
    active: Active,
    file: usize,
    bytes: Vec<u8>,
    start: u64,
    next: u64,
    error: Option<(usize, io::Error)>,
}

impl ReadWindow {
    pub fn finish(&mut self, id: usize) {
        if self.active.as_ref().is_some_and(|(current, _)| *current == id) {
            self.active = None;
            self.bytes.clear();
        }
    }

    #[cfg(test)]
    pub fn capacity(&self) -> usize { self.bytes.capacity() }

    pub fn take_error(&mut self) -> Option<(usize, io::Error)> { self.error.take() }
}

fn read_file(file: &mut (impl Read + Seek), position: &mut u64, offset: u64, buf: &mut [u8]) -> io::Result<()> {
    while *position != offset {
        match file.seek(SeekFrom::Start(offset)) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => { *position = result?; break; }
        }
    }
    #[cfg(test)]
    tests::READS.with(|n| n.set(n.get() + 1));
    file.read_exact(buf)?;
    *position += buf.len() as u64;
    Ok(())
}

impl<F: Access + Send> Source for LocalFile<F> {
    fn len(&self) -> u64 { self.len }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> usize {
        if buf.is_empty() || offset >= self.len { return 0; }
        let window = &mut *self.window.lock().unwrap();
        if window.error.is_some() { return 0; }
        let file = match self.file.stream(self.id, &mut window.active, &mut self.position) {
            Ok(file) => file,
            Err(error) => { window.error = Some((self.id, error)); return 0; }
        };
        let remaining = self.len - offset;
        if remaining <= 1024 || remaining <= buf.len() as u64 {
            window.bytes.clear();
            let count = remaining.min(buf.len() as u64) as usize;
            if let Err(e) = read_file(file, &mut self.position, offset, &mut buf[..count]) {
                window.error = Some((self.id, e));
                return 0;
            }
            return count;
        }
        if window.file != self.id || offset != window.next || offset < window.start || offset - window.start >= window.bytes.len() as u64 {
            window.file = self.id;
            window.start = offset;
            let block = ((remaining - 1) / 1024 * 1024).min(FILE_BLOCK as u64) as usize;
            window.bytes.resize(block, 0);
            if let Err(e) = read_file(file, &mut self.position, offset, &mut window.bytes) {
                window.bytes.clear();
                window.error = Some((self.id, e));
                return 0;
            }
        }
        let available = &window.bytes[(offset - window.start) as usize..];
        let count = buf.len().min(available.len());
        buf[..count].copy_from_slice(&available[..count]);
        window.next = offset + count as u64;
        count
    }
}

pub fn open(path: &Path, id: usize, window: Arc<Mutex<ReadWindow>>) -> Result<SendFile, Message> {
    let failed = |e: io::Error| Message::Read(path.display().to_string(), e.to_string());
    if !std::fs::metadata(path).map_err(failed)?.is_file() { return Err(Message::NotFile(path.display().to_string())); }
    let file = Handle::open(path).map_err(failed)?;
    let stamp = Stamp::read(&file).map_err(failed)?;
    let len = stamp.size;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let modified = stamp.modified.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let file = Pending { path: path.to_owned(), stamp };
    Ok(SendFile { name, modified, source: Box::new(LocalFile { file, position: 0, len, id, window }) })
}

#[cfg(test)]
pub(crate) use tests::READS;

#[cfg(test)]
#[path = "../test/transfer_source.rs"]
mod tests;
