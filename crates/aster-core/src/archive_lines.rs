use regex::Regex;
use std::io::{self, BufRead};
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) const LIMIT: usize = 8 * 1024 * 1024;

pub(crate) fn too_long() -> io::Error {
    io::Error::other(crate::i18n::t("Archived text exceeds the 8 MiB processing limit"))
}

enum Part { More, Line, End }

fn append(reader: &mut impl BufRead, buffer: &mut Vec<u8>, limit: usize) -> io::Result<Part> {
    let bytes = reader.fill_buf()?;
    if bytes.is_empty() { return Ok(Part::End); }
    let bytes = &bytes[..bytes.len().min(8192)];
    let newline = bytes.iter().position(|&b| b == b'\n');
    let n = newline.unwrap_or(bytes.len());
    let needed = buffer.len() + n;
    if needed > limit { return Err(too_long()); }
    if needed > buffer.capacity() {
        let capacity = needed.max(2 * buffer.capacity()).min(LIMIT);
        buffer.reserve_exact(capacity - buffer.len());
    }
    buffer.extend_from_slice(&bytes[..n]);
    reader.consume(n + usize::from(newline.is_some()));
    Ok(if newline.is_some() { Part::Line } else { Part::More })
}

pub(crate) fn read(reader: &mut impl BufRead, buffer: &mut Vec<u8>, limit: usize) -> io::Result<Option<bool>> {
    buffer.clear();
    loop {
        match append(reader, buffer, limit)? {
            Part::More => {}
            Part::Line => return Ok(Some(true)),
            Part::End => return Ok((!buffer.is_empty()).then_some(false)),
        }
    }
}

fn ascii_matches(mut line: &[u8], needle: &[u8], exact: bool) -> usize {
    let last = needle[needle.len() - 1];
    if !line.contains(&last) && (exact || !last.is_ascii_alphabetic() || !line.contains(&(last ^ 32))) { return 0; }
    let mut count = 0;
    while line.len() >= needle.len() {
        let prefix = &line[..needle.len()];
        if if exact { prefix == needle } else { prefix.eq_ignore_ascii_case(needle) } {
            count += 1;
            line = &line[needle.len()..];
        } else {
            line = &line[1..];
        }
    }
    count
}

pub(crate) fn count(reader: &mut impl BufRead, buffer: &mut Vec<u8>, regex: &Regex, literal: Option<usize>, ascii: Option<(&[u8], bool)>, cancel: &AtomicBool) -> io::Result<Option<usize>> {
    buffer.clear();
    if cancel.load(Ordering::Acquire) { return Ok(None); }
    let bytes = reader.fill_buf()?;
    if let Some(end) = bytes[..bytes.len().min(8192)].iter().position(|&b| b == b'\n') {
        let line = &bytes[..end];
        let count = if let Some((needle, exact)) = ascii.filter(|_| line.is_ascii()) {
            ascii_matches(line, needle, exact)
        } else {
            let text = std::str::from_utf8(line).map_err(io::Error::other)?;
            regex.find_iter(text).filter(|m| !m.is_empty()).count()
        };
        reader.consume(end + 1);
        return Ok(Some(count));
    }
    let mut count = 0;
    let mut from = 0;
    loop {
        if cancel.load(Ordering::Acquire) { return Ok(None); }
        match append(reader, buffer, LIMIT)? {
            Part::End if buffer.is_empty() => return Ok(None),
            Part::End | Part::Line => {
                let text = std::str::from_utf8(buffer).map_err(io::Error::other)?;
                if from == 0 {
                    for hit in regex.find_iter(text) {
                        if cancel.load(Ordering::Relaxed) { return Ok(None); }
                        count += usize::from(!hit.is_empty());
                    }
                } else {
                    while let Some(hit) = regex.find_at(text, from) {
                        if cancel.load(Ordering::Relaxed) { return Ok(None); }
                        count += 1;
                        from = hit.end();
                    }
                }
                return Ok(Some(count));
            }
            Part::More => {}
        }
        let Some(chars) = literal.filter(|&n| n != 0) else { continue };
        let overlap = chars.saturating_mul(4).saturating_add(1);
        if buffer.len() < 65_536.max(overlap.saturating_mul(2)) { continue; }
        let text = match std::str::from_utf8(buffer) {
            Ok(text) => text,
            Err(error) if error.error_len().is_none() => std::str::from_utf8(&buffer[..error.valid_up_to()]).unwrap(),
            Err(error) => return Err(io::Error::other(error)),
        };
        let mut stop = text.len() - overlap;
        while !text.is_char_boundary(stop) { stop -= 1; }
        while let Some(hit) = regex.find_at(text, from) {
            if hit.start() >= stop { break; }
            if cancel.load(Ordering::Relaxed) { return Ok(None); }
            count += 1;
            from = hit.end();
        }
        from = from.max(stop);
        let discard = text[..from].char_indices().next_back().unwrap().0;
        buffer.drain(..discard);
        from -= discard;
    }
}
