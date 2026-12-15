const STRIDE: usize = 64;

pub struct Index {
    pub len: usize,
    pub bytes: Box<[usize]>,
}

impl Index {
    pub fn new(text: &str) -> Self {
        if text.is_ascii() { return Self { len: text.len(), bytes: Box::default() }; }
        let mut bytes = Vec::new();
        let mut len = 0usize;
        for (byte, _) in text.char_indices() {
            if len.is_multiple_of(STRIDE) { bytes.push(byte); }
            len += 1;
        }
        Self { len, bytes: bytes.into_boxed_slice() }
    }

    pub fn byte(&self, text: &str, position: usize) -> usize {
        if position >= self.len { return text.len(); }
        if self.bytes.is_empty() { return position; }
        let base = self.bytes[position / STRIDE];
        let chars = text[base..].char_indices();
        #[cfg(test)]
        let chars = chars.inspect(|_| tests::STEPS.set(tests::STEPS.get() + 1));
        let mut chars = chars;
        base + chars.nth(position % STRIDE).expect("document position").0
    }
}

#[cfg(test)]
#[path = "../test/text_index.rs"]
mod tests;
