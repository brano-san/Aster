const ESC: u8 = 27;
const LIMIT: usize = 48 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind { Sixel, Inline, Apc }

pub(crate) enum Part<'a> { Start(Kind, &'a mut Vec<u8>, &'a mut usize), CancelApc, Text(&'a [u8]), Image(Kind, &'a [u8], Vec<u8>), Query(u8), Control(crate::multiplexer::Event) }

#[derive(Default)]
pub(crate) struct Stream {
    pub(crate) replaying: bool,
    prefix: Vec<u8>,
    control: Option<crate::multiplexer::Reader>,
    image: Option<Kind>,
    data: Vec<u8>,
    continuation: bool,
    reserved: usize,
    escaped: bool,
    dropped: bool,
    plain: usize,
}

impl Stream {
    pub(crate) fn finish_replay(&mut self) {
        self.prefix.clear();
        self.discard_payload();
        self.replaying = false;
        self.plain = 0;
    }

    pub(crate) fn discard_payload(&mut self) {
        if self.image.is_some() {
            self.dropped = true;
            self.data = Vec::new();
        }
    }

    pub(crate) fn next_image_boundary(&mut self, bytes: &[u8], continued: bool) -> usize {
        let start = if !continued && self.control.is_none() && self.image.is_none() && self.prefix.is_empty() { plain_prefix(bytes,true) } else { 0 };
        self.plain = start;
        let mut escaped = self.escaped || self.prefix.last() == Some(&ESC) || continued;
        for (i,&byte) in bytes[start..].iter().enumerate() {
            if byte == 7 || escaped && byte == b'\\' { return start + i + 1; }
            escaped = byte == ESC;
        }
        bytes.len()
    }

    pub(crate) fn osc_prefix(&self) -> u8 {
        match self.prefix.as_slice() {
            b"\x1b" => 1,
            b"\x1b]" => 2,
            _ => 0,
        }
    }

    pub(crate) fn in_control_mode(&self) -> bool { self.control.is_some() }

    pub(crate) fn feed(&mut self, mut bytes: &[u8], enabled: bool, multiplexer: bool, mut emit: impl FnMut(Part<'_>)) {
        if self.plain != 0 {
            let count = self.plain.min(bytes.len());
            self.plain -= count;
            emit(Part::Text(&bytes[..count]));
            bytes = &bytes[count..];
        }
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
                    if self.continuation && !self.dropped && !self.prefix.ends_with(b";") {
                        let head = bytes[..end].iter().position(|&b| b == b';').map_or(end,|i| i+1);
                        if self.prefix.len()+head > 3+4097 {
                            self.discard_payload();
                            emit(Part::CancelApc);
                        } else { self.prefix.extend_from_slice(&bytes[..head]); }
                        bytes = &bytes[head..];
                        continue;
                    }
                    let limit = LIMIT.saturating_sub(self.reserved);
                    let needed = self.data.len().saturating_add(end);
                    if !self.dropped && (needed > limit || !enabled) {
                        self.discard_payload();
                        if kind == Kind::Apc { emit(Part::CancelApc); }
                    }
                    if !self.dropped {
                        if needed > self.data.capacity() {
                            let next = needed.max(self.data.capacity()*2).min(limit);
                            self.data.reserve_exact(next-self.data.len());
                        }
                        self.data.extend_from_slice(&bytes[..end]);
                    }
                    bytes = &bytes[end..];
                    continue;
                }
                let b = bytes[0];
                bytes = &bytes[1..];
                let was_escaped = std::mem::replace(&mut self.escaped, b == ESC);
                if b == ESC { continue; }
                let complete = (was_escaped && b == b'\\') || (kind == Kind::Inline && b == 7);
                if complete || was_escaped || matches!(b, 24 | 26) {
                    if self.continuation && self.prefix.len() == 3 { self.prefix.push(b';'); }
                    if complete && enabled && !self.dropped { emit(Part::Image(kind, &self.prefix, std::mem::take(&mut self.data))); }
                    else if kind == Kind::Apc && !self.dropped { emit(Part::CancelApc); }
                    self.image = None;
                    self.prefix.clear();
                    self.data = Vec::new();
                    self.dropped = false;
                    if was_escaped && !complete { self.prefix.push(ESC); self.prefix.push(b); emit(Part::Text(&self.prefix)); self.prefix.clear(); }
                }
                continue;
            }
            if self.prefix.is_empty() {
                let end = plain_text_len(bytes);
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
            } else if !KEYS.iter().any(|key| key.starts_with(p)) {
                emit(Part::Text(p)); self.prefix.clear();
            }
            if let Some(kind) = self.image {
                self.reserved = 0;
                emit(Part::Start(kind,&mut self.data,&mut self.reserved));
                self.continuation = !self.data.is_empty();
            }
        }
    }
}

const KEYS: [&[u8]; 5] = [b"\x1b_G", b"\x1b]1337;File=", b"\x1b[?1;1S", b"\x1b[?2;1S", b"\x1bP"];

fn plain_escape(rest: &[u8]) -> bool {
    match rest.get(1) {
        None | Some(b'P') => return false,
        Some(b'_' | b']' | b'[') => {}
        Some(_) => return true,
    }
    for end in 3..=rest.len() {
        let p = &rest[..end];
        if KEYS.contains(&p) { return false; }
        if !KEYS.iter().any(|key| key.starts_with(p)) { return true; }
    }
    false
}

fn plain_text_len(bytes: &[u8]) -> usize { plain_prefix(bytes,false) }

#[cfg(test)]
std::thread_local!(static CLASSIFIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

fn plain_prefix(bytes: &[u8], commands: bool) -> usize {
    #[cfg(test)]
    CLASSIFIED.set(CLASSIFIED.get()+bytes.len());
    let mut at = 0;
    while let Some(found) = bytes[at..].iter().position(|&b| b == ESC) {
        let rest = &bytes[at + found..];
        if commands && rest.starts_with(b"\x1b]133;C") || !plain_escape(rest) { return at + found; }
        at += found + 1;
    }
    bytes.len()
}

#[cfg(test)]
#[path = "../test/graphics_stream.rs"]
mod tests;
