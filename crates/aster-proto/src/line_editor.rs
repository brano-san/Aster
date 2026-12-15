use crate::input::{parse_hex, Processed};
use std::collections::VecDeque;

const RETAINED_CAPACITY: usize = 1024 * 1024;

pub(crate) struct Editor {
    hex: bool,
    line: String,
    cursor: usize,
    history: VecDeque<String>,
    entry: Option<usize>,
    draft: (String, usize),
    utf8: Vec<u8>,
    sequence: Option<String>,
    device_column: Option<usize>,
    device_pending: Vec<u8>,
}

impl Editor {
    pub fn new(hex: bool) -> Self {
        Self { hex, line: String::new(), cursor: 0, history: VecDeque::new(), entry: None, draft: Default::default(),
            utf8: Vec::new(), sequence: None, device_column: None, device_pending: Vec::new() }
    }

    fn prompt(&self) -> &[u8] { if self.hex { b"hex> " } else { b"> " } }

    pub fn draw(&self, out: &mut Vec<u8>) {
        out.push(b'\r');
        out.extend_from_slice(self.prompt());
        out.extend_from_slice(self.line.as_bytes());
        out.extend_from_slice(b"\x1b[K");
        if self.cursor < self.line.len() {
            out.push(b'\r');
            out.extend_from_slice(self.prompt());
            out.extend_from_slice(&self.line.as_bytes()[..self.cursor]);
        }
    }

    pub fn device_output(&mut self, data: Vec<u8>, width: fn(char) -> usize) -> Vec<u8> {
        if data.is_empty() { return data; }
        self.device_pending.extend(data);
        let mut text = String::new();
        crate::utf8::decode(&mut self.device_pending, &mut text);
        if text.is_empty() { return Vec::new(); }
        let mut out = b"\r\x1b[K".to_vec();
        if let Some(column) = self.device_column {
            out.extend_from_slice(b"\x1b[A\r");
            if column > 0 { out.extend_from_slice(format!("\x1b[{column}C").as_bytes()); }
        }
        let mut column = self.device_column.unwrap_or_default();
        let mut chars = text.char_indices();
        while let Some((index, ch)) = chars.next() {
            if ch == '\x1b' {
                let complete = match chars.next() {
                    Some((_, '[')) => chars.by_ref().any(|(_, c)| ('@'..='~').contains(&c)),
                    Some((_, ']')) => chars.by_ref().any(|(i, c)| c == '\x07' || c == '\\' && text[..i].ends_with('\x1b')),
                    Some(_) => true,
                    None => false,
                };
                if !complete {
                    if text.len() - index < 4096 { self.device_pending.splice(..0, text[index..].bytes()); }
                    text.truncate(index);
                    break;
                }
                continue;
            }
            column = match ch {
                '\r' | '\n' => 0,
                '\u{8}' => column.saturating_sub(1),
                '\t' => (column / 8 + 1) * 8,
                _ => column + width(ch),
            };
        }
        if text.is_empty() { return Vec::new(); }
        out.extend_from_slice(text.as_bytes());
        self.device_column = (!text.ends_with('\n')).then_some(column);
        if self.device_column.is_some() { out.extend_from_slice(b"\r\n"); }
        self.draw(&mut out);
        out
    }

    fn previous(&self) -> usize {
        self.line[..self.cursor].char_indices().next_back().map_or(0, |(pos, _)| pos)
    }

    fn next(&self) -> usize {
        self.line[self.cursor..].chars().next().map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }

    fn history(&mut self, older: bool) -> bool {
        if self.history.is_empty() { return false; }
        let index = match (self.entry, older) {
            (None, false) | (Some(0), true) => return false,
            (None, true) => {
                self.draft = (self.line.clone(), self.cursor);
                self.history.len() - 1
            }
            (Some(current), true) => current - 1,
            (Some(current), false) => current + 1,
        };
        if let Some(line) = self.history.get(index) {
            self.entry = Some(index);
            self.line.clone_from(line);
            self.cursor = self.line.len();
        } else {
            self.entry = None;
            (self.line, self.cursor) = std::mem::take(&mut self.draft);
        }
        true
    }

    fn erase_to(&mut self, start: usize) -> bool {
        if start == self.cursor { return false; }
        self.line.replace_range(start..self.cursor, "");
        self.cursor = start;
        true
    }

    fn control(&mut self, key: char) -> bool {
        match key {
            '\u{1}' => self.cursor = 0,
            '\u{5}' => self.cursor = self.line.len(),
            '\u{b}' => self.line.truncate(self.cursor),
            '\u{15}' => return self.erase_to(0),
            '\u{17}' => {
                let left = self.line[..self.cursor].trim_end();
                let start = left.trim_end_matches(|c: char| !c.is_whitespace()).len();
                return self.erase_to(start);
            }
            '\u{8}' | '\u{7f}' => return self.erase_to(self.previous()),
            _ => return false,
        }
        true
    }

    fn sequence(&mut self, seq: &str) -> bool {
        match seq {
            "A" => return self.history(true),
            "B" => return self.history(false),
            "C" => self.cursor = self.next(),
            "D" => self.cursor = self.previous(),
            "H" | "1~" | "7~" => self.cursor = 0,
            "F" | "4~" | "8~" => self.cursor = self.line.len(),
            "3~" => { let end = self.next(); self.line.replace_range(self.cursor..end, ""); }
            _ => return false,
        }
        true
    }

    fn submit(&mut self, interrupt: bool, result: &mut Processed) {
        self.device_column = None;
        self.cursor = self.line.len();
        self.draw(&mut result.echo);
        if interrupt {
            result.send.push(3);
            result.echo.extend_from_slice(b"^C");
        } else {
            if self.hex {
                if let Some(bytes) = parse_hex(&self.line) { result.send.extend(bytes); }
                else { result.echo.extend_from_slice(b"\r\n[invalid hex]"); }
            } else {
                result.send.extend_from_slice(self.line.as_bytes());
                result.send.push(b'\r');
            }
            if !self.line.is_empty() && self.history.back() != Some(&self.line) {
                if self.history.len() == 100 { self.history.pop_front(); }
                let entry = if self.line.capacity() > RETAINED_CAPACITY { std::mem::take(&mut self.line) } else { self.line.clone() };
                self.history.push_back(entry);
            }
        }
        result.echo.extend_from_slice(b"\r\n");
        self.line.clear();
        if self.line.capacity() > RETAINED_CAPACITY { self.line = String::new(); }
        self.cursor = 0;
        self.entry = None;
        self.draft = Default::default();
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Processed {
        self.utf8.extend_from_slice(bytes);
        let mut text = String::new();
        crate::utf8::decode(&mut self.utf8, &mut text);
        if self.utf8.capacity() > RETAINED_CAPACITY { self.utf8.shrink_to_fit(); }
        if self.cursor > 0 && self.cursor == self.line.len() && self.sequence.is_none() && !text.chars().any(char::is_control) {
            self.line.push_str(&text);
            self.cursor = self.line.len();
            return Processed { send: Vec::new(), echo: text.into_bytes() };
        }
        let mut result = Processed::default();
        let mut changed = false;
        let start = self.line.len();
        let mut append = start > 0 && self.cursor == start && self.sequence.is_none();
        for c in text.chars() {
            if c == '\u{1b}' { append = false; self.sequence = Some(String::new()); continue; }
            if let Some(seq) = &mut self.sequence {
                if seq.is_empty() {
                    if matches!(c, '[' | 'O') { seq.push(c); } else { self.sequence = None; }
                } else if ('@'..='~').contains(&c) {
                    let mut seq = self.sequence.take().unwrap();
                    seq.push(c);
                    changed |= self.sequence(&seq[1..]);
                } else if seq.len() < 32 && c.is_ascii() { seq.push(c); } else { self.sequence = None; }
                continue;
            }
            if matches!(c, '\r' | '\n' | '\u{3}') {
                append = false;
                self.submit(c == '\u{3}', &mut result);
                changed = true;
            } else if c.is_control() {
                if self.control(c) {
                    append = false;
                    changed = true;
                }
            } else {
                self.line.insert(self.cursor, c);
                self.cursor += c.len_utf8();
                changed = true;
            }
        }
        if append {
            result.echo.extend_from_slice(&self.line.as_bytes()[start..]);
        } else if changed {
            self.draw(&mut result.echo);
        }
        result
    }
}

#[cfg(test)]
#[path = "../test/line_editor.rs"]
mod tests;
