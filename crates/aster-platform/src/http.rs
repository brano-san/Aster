use crate::PlatformError;

pub const MAX_RESPONSE: usize = 16 * 1024 * 1024;
pub type Headers = Vec<(String, String)>;
pub type Response = (u16, Headers, Vec<u8>);

pub struct Endpoint<'a> { pub host: &'a str, pub port: u16, pub resource: String }

pub fn validate<'a>(method: &str, url: &'a str, headers: &[(String, String)], body: &[u8]) -> Result<Endpoint<'a>, PlatformError> {
    let bad = || PlatformError::new(-1, "Invalid HTTPS request");
    if !matches!(method, "GET" | "PUT") || body.len() > MAX_RESPONSE || url.contains(['#', '\\'])
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
        || headers.iter().any(|(k, v)| k.is_empty() || !k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') || v.chars().any(char::is_control)) { return Err(bad()); }
    let rest = url.strip_prefix("https://").ok_or_else(bad)?;
    let (authority, resource) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    if authority.is_empty() || authority.contains('@') { return Err(bad()); }
    let (host, suffix) = if let Some(ip) = authority.strip_prefix('[') {
        let (ip, suffix) = ip.split_once(']').ok_or_else(bad)?;
        ip.parse::<std::net::Ipv6Addr>().map_err(|_| bad())?;
        (ip, suffix)
    } else {
        let split = authority.find(':').unwrap_or(authority.len());
        let (name, suffix) = authority.split_at(split);
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.')) { return Err(bad()); }
        (name, suffix)
    };
    let port = if suffix.is_empty() { 443 } else { suffix.strip_prefix(':').and_then(|p| p.parse::<u16>().ok()).filter(|p| *p != 0).ok_or_else(bad)? };
    let resource = if resource.starts_with('/') { resource.into() } else { format!("/{resource}") };
    Ok(Endpoint { host, port, resource })
}

pub fn check_response(status: Option<u16>) -> Result<(), PlatformError> {
    match status {
        Some(200) => Ok(()),
        Some(code) => Err(PlatformError::new(i64::from(code), format!("HTTP {code}"))),
        None => Err(PlatformError::new(-1, "missing response status")),
    }
}

pub const CANCELLED: i64 = -2;
pub const TOO_LARGE: i64 = -3;

type Progress<'a> = dyn FnMut(u64, Option<u64>) -> bool + 'a;

pub struct Download<'a> {
    out: &'a mut dyn std::io::Write,
    progress: &'a mut Progress<'a>,
    received: u64,
    total: Option<u64>,
}

impl<'a> Download<'a> {
    pub fn begin(out: &'a mut dyn std::io::Write, progress: &'a mut Progress<'a>, total: Option<u64>) -> Result<Self, PlatformError> {
        let mut download = Self { out, progress, received: 0, total };
        download.check(0, total)?;
        Ok(download)
    }

    fn check(&mut self, next: u64, total: Option<u64>) -> Result<(), PlatformError> {
        const LIMIT: u64 = 256 << 20;
        if next > LIMIT || total.is_some_and(|size| size > LIMIT) { return Err(PlatformError::new(TOO_LARGE, "invalid download size")); }
        if total.is_some() && self.total.is_some() && total != self.total {
            return Err(PlatformError::new(-1, "conflicting download sizes"));
        }
        self.total = total.or(self.total);
        if self.total.is_some_and(|size| next > size) { return Err(PlatformError::new(-1, "invalid download size")); }
        if !(self.progress)(next, self.total) { return Err(PlatformError::new(CANCELLED, "cancelled")); }
        Ok(())
    }

    pub fn checkpoint(&mut self, total: Option<u64>) -> Result<(), PlatformError> {
        self.check(self.received, total)
    }

    pub fn wait<T>(&mut self, events: &std::sync::mpsc::Receiver<T>, mut deadline: impl FnMut() -> Result<(), PlatformError>) -> Result<T, PlatformError> {
        use std::sync::mpsc::RecvTimeoutError;
        loop {
            deadline()?;
            match events.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(value) => return Ok(value),
                Err(RecvTimeoutError::Timeout) => self.checkpoint(None)?,
                Err(RecvTimeoutError::Disconnected) => return Err(PlatformError::new(-1, "download interrupted")),
            }
        }
    }

    pub fn received(&self) -> u64 { self.received }

    pub fn chunk(&mut self, bytes: &[u8], total: Option<u64>) -> Result<(), PlatformError> {
        let next = self.received.checked_add(bytes.len() as u64).ok_or_else(|| PlatformError::new(-1, "invalid download size"))?;
        self.check(next, total)?;
        self.out.write_all(bytes).map_err(|e| PlatformError::new(-1, e.to_string()))?;
        self.received = next;
        Ok(())
    }

    pub fn finish(mut self, total: Option<u64>) -> Result<(), PlatformError> {
        self.checkpoint(total)?;
        if self.total.is_some_and(|t| t != self.received) {
            return Err(PlatformError::new(-1, format!("the connection closed after {} bytes", self.received)));
        }
        Ok(())
    }
}

pub struct Body {
    bytes: Vec<u8>,
    limit: u64,
}

impl Body {
    pub fn new(limit: u64) -> Self { Self { bytes: Vec::new(), limit } }

    pub fn receive(&mut self, progress: &mut Progress<'_>, transfer: impl FnOnce(&mut dyn std::io::Write, &mut Progress<'_>) -> Result<(), PlatformError>) -> Result<(), PlatformError> {
        let limit = self.limit;
        let mut exceeded = false;
        let result = transfer(self, &mut |received, total| {
            exceeded |= received > limit || total.is_some_and(|size| size > limit);
            !exceeded && progress(received, total)
        });
        if exceeded { return Err(PlatformError::new(TOO_LARGE, "invalid download size")); }
        result
    }

    pub fn into_bytes(self) -> Vec<u8> { self.bytes }
}

impl std::io::Write for Body {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let limit = usize::try_from(self.limit).unwrap_or(usize::MAX);
        let len = self.bytes.len();
        if bytes.len() > limit - len { return Err(std::io::Error::other("invalid download size")); }
        if len + bytes.len() > self.bytes.capacity() {
            let capacity = self.bytes.capacity().saturating_mul(2).max(len + bytes.len()).min(limit);
            self.bytes.try_reserve_exact(capacity - len).map_err(std::io::Error::other)?;
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

#[cfg(test)]
#[path = "../test/http.rs"]
mod tests;
