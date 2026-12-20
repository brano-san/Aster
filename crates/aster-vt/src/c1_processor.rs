use alacritty_terminal::vte::ansi::{Handler, Processor, StdSyncHandler};

const C1_LEAD: u8 = 0xC2;

#[derive(Default)]
pub(crate) struct C1Processor {
    processor: Processor<StdSyncHandler>,
    held_lead: bool,
}

impl C1Processor {
    pub(crate) fn advance<H: Handler>(&mut self, handler: &mut H, bytes: &[u8]) {
        if bytes.is_empty() {
            self.processor.advance(handler, bytes);
            return;
        }
        let joined;
        let bytes = if std::mem::take(&mut self.held_lead) {
            joined = [&[C1_LEAD], bytes].concat();
            joined.as_slice()
        } else {
            bytes
        };
        let bytes = match bytes.split_last() {
            Some((&C1_LEAD, rest)) => {
                self.held_lead = true;
                rest
            }
            _ => bytes,
        };
        self.processor.advance(handler, bytes);
    }
}

impl std::ops::Deref for C1Processor {
    type Target = Processor<StdSyncHandler>;
    fn deref(&self) -> &Self::Target { &self.processor }
}

impl std::ops::DerefMut for C1Processor {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.processor }
}
