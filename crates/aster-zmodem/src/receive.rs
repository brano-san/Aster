use crate::frame::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RxEvent {
    Send(Vec<u8>),
    FileStart { name: String, size: Option<u64> },
    Data(Vec<u8>),
    FileEnd,
    Done,
    Aborted,
}

pub struct Receiver {
    decoder: Decoder,
    pending: Option<Header>,
    position: u32,
    offer: Option<(Header, Vec<u8>)>,
    accepting: bool,
    finished: bool,
    rest: Vec<u8>,
}

fn ready() -> Vec<u8> { hex_header(Header::new(ZRINIT, [0, 0, 0, CANFDX | CANOVIO | CANFC32])) }
fn reply(kind: u8, position: u32) -> RxEvent { RxEvent::Send(hex_header(Header::at(kind, position))) }

impl Receiver {
    pub fn new() -> Self {
        Self { decoder: Decoder::new(), pending: None, position: 0, offer: None, accepting: false, finished: false, rest: Vec::new() }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<RxEvent> {
        if self.finished { return Vec::new(); }
        let mut out = Vec::new();
        for (consumed, item) in self.decoder.feed_counted(bytes) {
            match item {
                Item::Cancel => { self.finished = true; out.push(RxEvent::Aborted); }
                Item::BadCrc if self.offer.is_some() => { self.accepting = false; out.push(reply(ZRPOS, self.position)); }
                Item::Header(h) => {
                    self.pending = Some(h);
                    self.accepting = false;
                    match h.kind {
                        ZRQINIT => out.push(RxEvent::Send(ready())),
                        ZDATA if self.offer.is_some() => {
                            self.accepting = h.position() == self.position;
                            if !self.accepting { out.push(reply(ZRPOS, self.position)); }
                        }
                        ZEOF if self.offer.is_some() && h.position() == self.position => {
                            self.offer = None;
                            out.push(RxEvent::FileEnd);
                            out.push(RxEvent::Send(ready()));
                        }
                        ZFIN if self.offer.is_some() => { out.push(RxEvent::Send(self.abort())); out.push(RxEvent::Aborted); }
                        ZFIN => { out.push(reply(ZFIN, 0)); out.push(RxEvent::Done); self.finished = true; }
                        _ => {}
                    }
                }
                Item::Subpacket { data, end } => {
                    match self.pending {
                        Some(Header { kind: ZSINIT, .. }) => { out.push(reply(ZACK, 0)); self.pending = None; }
                        Some(header @ Header { kind: ZFILE, .. }) => {
                            self.offer_file(header, data, &mut out);
                        }
                        Some(Header { kind: ZDATA, .. }) if self.offer.is_some() && self.accepting => {
                            if let Some(position) = self.position.checked_add(data.len() as u32) {
                                self.position = position;
                                if !data.is_empty() { out.push(RxEvent::Data(data)); }
                                if matches!(end, ZCRCW | ZCRCQ) { out.push(reply(ZACK, self.position)); }
                            } else { out.push(RxEvent::Send(self.abort())); out.push(RxEvent::Aborted); }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            if self.finished { self.rest = bytes[consumed..].to_vec(); break; }
        }
        out
    }

    fn offer_file(&mut self, header: Header, data: Vec<u8>, out: &mut Vec<RxEvent>) {
        self.pending = None;
        if let Some((active, info)) = &self.offer {
            if *active == header && *info == data {
                out.push(reply(ZRPOS, self.position));
            } else {
                out.push(RxEvent::Send(self.abort()));
                out.push(RxEvent::Aborted);
            }
            return;
        }
        let mut parts = data.split(|b| *b == 0);
        let raw = String::from_utf8_lossy(parts.next().unwrap_or_default());
        let base = raw.rsplit(['/', '\\']).next().unwrap_or_default();
        let name = if matches!(base, "" | "." | "..") { "file" } else { base }.to_owned();
        let size = parts.next().and_then(|part| std::str::from_utf8(part).ok()).and_then(|s| s.split_whitespace().next()).and_then(|s| s.parse().ok());
        self.position = 0;
        self.offer = Some((header, data));
        out.push(RxEvent::FileStart { name, size });
        out.push(reply(ZRPOS, 0));
    }

    pub fn rest(&mut self) -> Vec<u8> { std::mem::take(&mut self.rest) }

    pub fn skip(&mut self) -> Vec<u8> {
        if self.finished || self.offer.is_none() { return Vec::new(); }
        self.offer = None;
        self.accepting = false;
        self.pending = None;
        self.decoder = Decoder::new();
        hex_header(Header::new(ZSKIP, [0; 4]))
    }

    pub fn abort(&mut self) -> Vec<u8> {
        self.finished = true;
        abort_sequence().to_vec()
    }

    pub fn finished(&self) -> bool { self.finished }
}

impl Default for Receiver { fn default() -> Self { Self::new() } }

#[cfg(test)]
#[path = "../test/receive.rs"]
mod tests;
