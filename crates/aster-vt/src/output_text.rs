use crate::OutputObserver;

#[derive(Clone, Copy, Default)]
enum State { #[default] Text, Escape, Intermediate, Csi, String, StringEscape }

#[derive(Default)]
struct PlainText { state: State, carriage_return: bool }

impl PlainText {
    fn feed(&mut self, data: &[u8], out: &mut Vec<u8>) {
        use State::*;
        for &b in data {
            self.state = match (self.state, b) {
                (_, 0x18 | 0x1a) => Text,
                (String | StringEscape, 27) => StringEscape,
                (StringEscape, b'\\') | (String, 7) => Text,
                (String | StringEscape, _) => String,
                (_, 27) => Escape,
                (Escape, b'[') => Csi,
                (Escape, b']' | b'P' | b'_' | b'^' | b'X') => String,
                (Escape | Intermediate, 0x20..=0x2f) => Intermediate,
                (Escape | Intermediate, _) | (Csi, 0x40..=0x7e) => Text,
                (Csi, _) => Csi,
                (Text, b'\r') => { out.push(b'\n'); self.carriage_return = true; Text }
                (Text, b'\n') => {
                    if !self.carriage_return { out.push(b); }
                    self.carriage_return = false;
                    Text
                }
                (Text, b'\t' | 0x20..=0x7e | 0x80..=0xff) => { self.carriage_return = false; out.push(b); Text }
                (Text, _) => Text,
            };
        }
    }
}

pub(crate) fn observe(mut observer: OutputObserver) -> OutputObserver {
    let mut plain = PlainText::default();
    let mut buffer = Vec::new();
    Box::new(move |data| {
        data.chunks(8192).any(|chunk| {
            buffer.clear();
            plain.feed(chunk, &mut buffer);
            !buffer.is_empty() && observer(&buffer)
        })
    })
}

#[cfg(test)]
#[path = "../test/output_text.rs"]
mod tests;
