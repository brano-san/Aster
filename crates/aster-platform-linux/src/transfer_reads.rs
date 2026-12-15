pub(crate) fn file_uri_path(uri: &str) -> Option<String> {
    let rest = uri.trim().strip_prefix("file://")?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(path.len());
    let mut iter = path.bytes();
    while let Some(b) = iter.next() {
        if b == b'%' {
            let hi = (iter.next()? as char).to_digit(16)?;
            let lo = (iter.next()? as char).to_digit(16)?;
            bytes.push((hi * 16 + lo) as u8);
        } else {
            bytes.push(b);
        }
    }
    String::from_utf8(bytes).ok().filter(|path| !path.chars().any(char::is_control))
}

pub(crate) const MAX_DROP_BYTES: u64 = 4 * 1024 * 1024;
pub(crate) const MAX_DROP_FILES: usize = 4096;

pub fn drop_paths(reader: impl std::io::Read) -> Vec<String> {
    use std::io::Read;
    let mut list = String::new();
    if reader.take(MAX_DROP_BYTES + 1).read_to_string(&mut list).is_err() || list.len() as u64 > MAX_DROP_BYTES { return Vec::new(); }
    let mut paths = Vec::new();
    for line in list.split(['\r', '\n']).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        if let Some(path) = file_uri_path(line) {
            if paths.len() == MAX_DROP_FILES { return Vec::new(); }
            paths.push(path);
        }
    }
    paths
}

pub fn bounded_text(mut text: String, limit: usize) -> std::io::Result<String> {
    if text.len() > limit { return Err(std::io::ErrorKind::ResourceBusy.into()); }
    if text.capacity() > limit { text.shrink_to_fit(); }
    Ok(text)
}

pub fn charge(text: String, used: &std::sync::Arc<std::sync::atomic::AtomicUsize>) -> std::io::Result<aster_platform::ClipboardData> {
    let text = bounded_text(text, 64 << 20)?;
    let credit = aster_platform::byte_credit::Credit::reserve(used, text.capacity(), 64 << 20).ok_or(std::io::ErrorKind::ResourceBusy)?;
    Ok(aster_platform::ClipboardData::ReservedText(text, credit))
}

const MAX_READS: usize = 4;

pub struct Reads<T> {
    tx: std::sync::mpsc::Sender<(u64, T)>,
    rx: std::sync::mpsc::Receiver<(u64, T)>,
    outstanding: usize,
    next: u64,
}

impl<T> Default for Reads<T> {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self { tx, rx, outstanding: 0, next: 0 }
    }
}

impl<T: Send + 'static> Reads<T> {
    pub fn submit(&mut self, read: impl FnOnce() -> T + Send + 'static, wake: impl FnOnce() + Send + 'static) -> std::io::Result<u64> {
        if self.outstanding == MAX_READS { return Err(std::io::ErrorKind::WouldBlock.into()); }
        let ticket = self.next;
        let tx = self.tx.clone();
        std::thread::Builder::new().name("aster-transfer-read".into()).spawn(move || {
            if tx.send((ticket, read())).is_ok() { wake(); }
        })?;
        self.next = self.next.wrapping_add(1);
        self.outstanding += 1;
        Ok(ticket)
    }

    pub fn completed(&mut self) -> Option<(u64, T)> {
        let reply = self.rx.try_recv().ok()?;
        self.outstanding -= 1;
        Some(reply)
    }
}

#[cfg(test)]
#[path = "../test/transfer_reads.rs"]
mod tests;
