use crate::input::{parse_hex, Processed};
use std::collections::VecDeque;
use std::sync::Arc;

const RETAINED_CAPACITY: usize = 1024 * 1024;
const HISTORY_CAPACITY: usize = 16 * 1024 * 1024;

struct Draw {
    at: usize,
    prompt: &'static [u8],
    line: Arc<String>,
    cursor: usize,
}

#[derive(Default)]
pub struct Echo {
    bytes: Vec<u8>,
    draws: Vec<Draw>,
}

impl Echo {
    pub(crate) fn plain(bytes: Vec<u8>) -> Self { Self { bytes, draws: Vec::new() } }

    pub fn is_empty(&self) -> bool { self.bytes.is_empty() && self.draws.is_empty() }

    pub fn segments(&self) -> impl Iterator<Item = &[u8]> {
        let mut start = 0;
        let tail = self.draws.last().map_or(0, |draw| draw.at);
        self.draws.iter().flat_map(move |draw| {
            let before = &self.bytes[start..draw.at];
            start = draw.at;
            let restore = draw.cursor < draw.line.len();
            [before, b"\r", draw.prompt, draw.line.as_bytes(), b"\x1b[K", if restore { b"\r" } else { b"" },
                if restore { draw.prompt } else { b"" }, if restore { &draw.line.as_bytes()[..draw.cursor] } else { b"" }]
        }).chain([&self.bytes[tail..]]).filter(|bytes| !bytes.is_empty())
    }
}

pub(crate) struct Editor {
    hex: bool,
    line: Arc<String>,
    cursor: usize,
    history: VecDeque<Arc<String>>,
    history_bytes: usize,
    entry: Option<usize>,
    draft: (Arc<String>, usize),
    utf8: Vec<u8>,
    sequence: Option<String>,
    device_column: Option<usize>,
    device_pending: Vec<u8>,
}

impl Editor {
    pub fn new(hex: bool) -> Self {
        Self { hex, line: Arc::default(), cursor: 0, history: VecDeque::new(), history_bytes: 0, entry: None, draft: Default::default(),
            utf8: Vec::new(), sequence: None, device_column: None, device_pending: Vec::new() }
    }

    fn prompt(&self) -> &'static [u8] { if self.hex { b"hex> " } else { b"> " } }

    fn redraw(&self, out: &mut Vec<u8>, draws: Option<&mut Vec<Draw>>) {
        if let Some(draws) = draws {
            draws.push(Draw { at: out.len(), prompt: self.prompt(), line: self.line.clone(), cursor: self.cursor });
        } else {
            self.draw(out);
        }
    }

    pub fn draw(&self, out: &mut Vec<u8>) {
        let restore = if self.cursor < self.line.len() { 1 + self.prompt().len() + self.cursor } else { 0 };
        out.reserve(4 + self.prompt().len() + self.line.len() + restore);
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
        let mut out = self.device_text(data, width);
        if !out.is_empty() { self.draw(&mut out); }
        out
    }

    pub fn device_echo(&mut self, data: Vec<u8>, width: fn(char) -> usize) -> Echo {
        let mut echo = Echo::plain(self.device_text(data, width));
        if !echo.is_empty() { self.redraw(&mut echo.bytes, Some(&mut echo.draws)); }
        echo
    }

    fn device_text(&mut self, data: Vec<u8>, width: fn(char) -> usize) -> Vec<u8> {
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
        Arc::make_mut(&mut self.line).replace_range(start..self.cursor, "");
        self.cursor = start;
        true
    }

    fn control(&mut self, key: char) -> bool {
        match key {
            '\u{1}' => self.cursor = 0,
            '\u{5}' => self.cursor = self.line.len(),
            '\u{b}' => Arc::make_mut(&mut self.line).truncate(self.cursor),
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
            "3~" => { let end = self.next(); Arc::make_mut(&mut self.line).replace_range(self.cursor..end, ""); }
            _ => return false,
        }
        true
    }

    fn submit(&mut self, interrupt: bool, result: &mut Processed, draws: Option<&mut Vec<Draw>>) {
        self.device_column = None;
        self.cursor = self.line.len();
        if !interrupt && self.line.capacity() > RETAINED_CAPACITY && self.line.len() < self.line.capacity() / 2 {
            self.line = Arc::new(self.line.as_str().to_owned());
        }
        self.redraw(&mut result.echo, draws);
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
                let capacity = self.line.capacity();
                while !self.history.is_empty() && (self.history.len() == 100 || self.history_bytes + capacity > HISTORY_CAPACITY) {
                    self.history_bytes -= self.history.pop_front().unwrap().capacity();
                }
                self.history_bytes += capacity;
                self.history.push_back(self.line.clone());
            }
        }
        result.echo.extend_from_slice(b"\r\n");
        if let Some(line) = Arc::get_mut(&mut self.line).filter(|line| line.capacity() <= RETAINED_CAPACITY) {
            line.clear();
        } else {
            self.line = Arc::default();
        }
        self.cursor = 0;
        self.entry = None;
        if self.draft.0.capacity() != 0 { self.draft = Default::default(); }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Processed {
        self.process(bytes, None)
    }

    pub fn feed_echo(&mut self, bytes: &[u8]) -> (Vec<u8>, Echo) {
        let mut draws = Vec::new();
        let Processed { send, echo } = self.process(bytes, Some(&mut draws));
        (send, Echo { bytes: echo, draws })
    }

    fn process(&mut self, bytes: &[u8], mut draws: Option<&mut Vec<Draw>>) -> Processed {
        self.utf8.extend_from_slice(bytes);
        let mut text = String::new();
        crate::utf8::decode(&mut self.utf8, &mut text);
        if self.utf8.capacity() > RETAINED_CAPACITY { self.utf8.shrink_to_fit(); }
        if self.cursor > 0 && self.cursor == self.line.len() && self.sequence.is_none() && !text.chars().any(char::is_control) {
            if !text.is_empty() { Arc::make_mut(&mut self.line).push_str(&text); }
            self.cursor = self.line.len();
            return Processed { send: Vec::new(), echo: text.into_bytes() };
        }
        let mut result = Processed::default();
        let mut changed = false;
        let start = self.line.len();
        let mut append = start > 0 && self.cursor == start && self.sequence.is_none();
        let mut chars = text.char_indices().peekable();
        while let Some((at, c)) = chars.next() {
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
                self.submit(c == '\u{3}', &mut result, draws.as_deref_mut());
                changed = true;
            } else if c.is_control() {
                if self.control(c) {
                    append = false;
                    changed = true;
                }
            } else {
                while chars.next_if(|(_, ch)| !ch.is_control()).is_some() {}
                let end = chars.peek().map_or(text.len(), |&(index, _)| index);
                Arc::make_mut(&mut self.line).insert_str(self.cursor, &text[at..end]);
                self.cursor += end - at;
                changed = true;
            }
        }
        if append {
            result.echo.extend_from_slice(&self.line.as_bytes()[start..]);
        } else if changed {
            self.redraw(&mut result.echo, draws);
        }
        result
    }
}

#[cfg(test)]
#[path = "../test/line_editor.rs"]
mod tests;
