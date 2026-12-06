const ESC: u8 = 27;
const LIMIT: usize = 48 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind { Sixel, Inline, Apc }

pub(crate) enum Part<'a> { Text(&'a [u8]), Image(Kind, &'a [u8], Vec<u8>), Query(u8), Control(crate::multiplexer::Event) }

#[derive(Default)]
pub(crate) struct Stream {
    prefix: Vec<u8>,
    control: Option<crate::multiplexer::Reader>,
    image: Option<Kind>,
    data: Vec<u8>,
    escaped: bool,
    dropped: bool,
}

impl Stream {
    pub(crate) fn next_image_boundary(&self, bytes: &[u8]) -> usize {
        if self.image.is_none() && self.prefix.is_empty() && !bytes.contains(&ESC) { return bytes.len(); }
        bytes.iter().enumerate().find(|&(i, &b)| b == 7 || b == b'\\' && (i == 0 && self.escaped || i > 0 && bytes[i - 1] == ESC)).map_or(bytes.len(), |(i, _)| i + 1)
    }

    pub(crate) fn in_control_mode(&self) -> bool { self.control.is_some() }

    pub(crate) fn feed(&mut self, mut bytes: &[u8], enabled: bool, multiplexer: bool, mut emit: impl FnMut(Part<'_>)) {
        while !bytes.is_empty() {
            if let Some(reader) = &mut self.control {
                let (used,exit) = reader.feed(bytes,|event| emit(Part::Control(event)));
                bytes = &bytes[used..];
                if exit { self.control = None; }
                continue;
            }
            if let Some(kind) = self.image {
                let end = bytes.iter().position(|&b| b == ESC || b == 24 || b == 26 || (kind == Kind::Inline && b == 7) || self.escaped).unwrap_or(bytes.len());
                if end > 0 {
                    if self.data.len().saturating_add(end) > LIMIT || !enabled { self.dropped = true; self.data.clear(); }
                    if !self.dropped { self.data.extend_from_slice(&bytes[..end]); }
                    bytes = &bytes[end..];
                    continue;
                }
                let b = bytes[0];
                bytes = &bytes[1..];
                let was_escaped = std::mem::replace(&mut self.escaped, b == ESC);
                if b == ESC { continue; }
                let complete = (was_escaped && b == b'\\') || (kind == Kind::Inline && b == 7);
                if complete || was_escaped || matches!(b, 24 | 26) {
                    if complete && enabled && !self.dropped { emit(Part::Image(kind, &self.prefix, std::mem::take(&mut self.data))); }
                    self.image = None;
                    self.prefix.clear();
                    self.data = Vec::new();
                    self.dropped = false;
                    if was_escaped && !complete { self.prefix.push(ESC); self.prefix.push(b); emit(Part::Text(&self.prefix)); self.prefix.clear(); }
                }
                continue;
            }
            if self.prefix.is_empty() {
                let end = bytes.iter().position(|&b| b == ESC).unwrap_or(bytes.len());
                if end != 0 { emit(Part::Text(&bytes[..end])); bytes = &bytes[end..]; continue; }
            }
            let b = bytes[0];
            bytes = &bytes[1..];
            if b == ESC && !self.prefix.is_empty() { emit(Part::Text(&self.prefix)); self.prefix.clear(); }
            self.prefix.push(b);
            let p = self.prefix.as_slice();
            if p == b"\x1b_G" { self.image = Some(Kind::Apc); }
            else if p == b"\x1b]1337;File=" { self.image = Some(Kind::Inline); }
            else if p == b"\x1b[?1;1S" || p == b"\x1b[?2;1S" {
                if enabled { emit(Part::Query(p[3] - b'0')); }
                self.prefix.clear();
            } else if let Some(params) = p.strip_prefix(b"\x1bP") {
                if params == b"1000p" && multiplexer { self.prefix.clear(); self.control = Some(Default::default()); emit(Part::Control(crate::multiplexer::Event::Enter)); }
                else if params.last() == Some(&b'q') { self.image = Some(Kind::Sixel); }
                else if params.len() >= 64 || !params.iter().all(|b| b.is_ascii_digit() || *b == b';') { emit(Part::Text(p)); self.prefix.clear(); }
            } else if ![b"\x1b_G".as_slice(), b"\x1b]1337;File=", b"\x1b[?1;1S", b"\x1b[?2;1S", b"\x1bP"].iter().any(|key| key.starts_with(p)) {
                emit(Part::Text(p)); self.prefix.clear();
            }
        }
    }
}
