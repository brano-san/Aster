use alacritty_terminal::vte::ansi::{Handler, Processor, StdSyncHandler};

#[derive(Default)]
pub(crate) struct WholeCharProcessor {
    processor: Processor<StdSyncHandler>,
    held: Vec<u8>,
    joined: Vec<u8>,
}

impl WholeCharProcessor {
    pub(crate) fn advance<H: Handler>(&mut self, handler: &mut H, bytes: &[u8]) {
        if bytes.is_empty() {
            self.processor.advance(handler, bytes);
            return;
        }
        if self.held.is_empty() {
            let split = bytes.len() - incomplete_tail(bytes);
            self.held.extend_from_slice(&bytes[split..]);
            self.processor.advance(handler, &bytes[..split]);
            return;
        }
        self.joined.clear();
        self.joined.append(&mut self.held);
        self.joined.extend_from_slice(bytes);
        let split = self.joined.len() - incomplete_tail(&self.joined);
        self.held.extend_from_slice(&self.joined[split..]);
        self.processor.advance(handler, &self.joined[..split]);
        if self.joined.capacity() > 64 * 1024 {
            self.joined = Vec::new();
        }
    }
}

fn incomplete_tail(bytes: &[u8]) -> usize {
    (1..=bytes.len().min(3))
        .find(|&len| {
            matches!(std::str::from_utf8(&bytes[bytes.len() - len..]),
                Err(error) if error.valid_up_to() == 0 && error.error_len().is_none())
        })
        .unwrap_or(0)
}

impl std::ops::Deref for WholeCharProcessor {
    type Target = Processor<StdSyncHandler>;
    fn deref(&self) -> &Self::Target { &self.processor }
}

impl std::ops::DerefMut for WholeCharProcessor {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.processor }
}
