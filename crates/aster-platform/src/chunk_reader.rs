pub fn append_bounded(queue: &mut std::collections::VecDeque<u8>, bytes: &[u8], limit: usize) {
    debug_assert!(queue.len() + bytes.len() <= limit);
    if queue.capacity() > limit / 2 && queue.len() + bytes.len() > queue.capacity() {
        queue.reserve_exact(limit - queue.len());
    }
    queue.extend(bytes);
}

#[derive(Default)]
pub struct Cursor {
    bytes: Vec<u8>,
    at: usize,
}

impl Cursor {
    pub fn with_prefix(bytes: Vec<u8>) -> Self { Self { bytes, at: 0 } }

    pub fn batch(&mut self, out: &mut Vec<u8>, mut wait: impl FnMut() -> Option<Vec<u8>>, mut ready: impl FnMut() -> Option<Vec<u8>>) -> usize {
        const LIMIT: usize = 8192;
        *out = Vec::new();
        while self.at == self.bytes.len() {
            self.bytes = Vec::new();
            self.at = 0;
            let Some(bytes) = wait() else { return 0 };
            self.bytes = bytes;
        }
        if self.at != 0 || self.bytes.len() > 64 << 10 {
            out.resize((self.bytes.len() - self.at).min(64 << 10), 0);
            return self.read(out, || None);
        }
        *out = std::mem::take(&mut self.bytes);
        for _ in 1..64 {
            if out.len() >= LIMIT { break; }
            let Some(bytes) = ready() else { break };
            if bytes.len() > LIMIT - out.len() {
                self.bytes = bytes;
                self.at = 0;
                break;
            }
            #[cfg(test)]
            let before = out.capacity();
            if !bytes.is_empty() && out.capacity() < LIMIT { out.reserve_exact(LIMIT - out.len()); }
            out.extend_from_slice(&bytes);
            #[cfg(test)]
            if out.capacity() != before { tests::GROWTH.set(tests::GROWTH.get() + 1); }
        }
        out.len()
    }

    pub fn read(&mut self, out: &mut [u8], mut next: impl FnMut() -> Option<Vec<u8>>) -> usize {
        if out.is_empty() { return 0; }
        while self.at == self.bytes.len() {
            let Some(bytes) = next() else { return 0 };
            self.bytes = bytes;
            self.at = 0;
        }
        let n = out.len().min(self.bytes.len() - self.at);
        out[..n].copy_from_slice(&self.bytes[self.at..self.at + n]);
        self.at += n;
        if self.at == self.bytes.len() { *self = Self::default(); }
        n
    }
}

#[cfg(test)]
#[path = "../test/chunk_reader.rs"]
mod tests;
