#[derive(Default)]
pub struct Cursor {
    bytes: Vec<u8>,
    at: usize,
}

impl Cursor {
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
        n
    }
}
