const STRIDE: usize = 64;

pub struct Index {
    pub len: usize,
    pub bytes: Box<[usize]>,
    stride: usize,
}

impl Index {
    pub fn new(text: &str) -> Self {
        if text.is_ascii() { return Self { len: text.len(), bytes: Box::default(), stride: STRIDE }; }
        let stride = STRIDE.max(text.len().div_ceil(262144));
        let mut bytes = Vec::new();
        let mut len = 0usize;
        for (byte, _) in text.char_indices() {
            if len.is_multiple_of(stride) { bytes.push(byte); }
            len += 1;
        }
        Self { len, bytes: bytes.into_boxed_slice(), stride }
    }

    pub fn byte(&self, text: &str, position: usize) -> usize {
        if position >= self.len { return text.len(); }
        if self.bytes.is_empty() { return position; }
        let base = self.bytes[position / self.stride];
        let chars = text[base..].char_indices();
        #[cfg(test)]
        let chars = chars.inspect(|_| tests::STEPS.set(tests::STEPS.get() + 1));
        let mut chars = chars;
        base + chars.nth(position % self.stride).expect("document position").0
    }
}

pub struct Points {
    samples: Box<[u32]>,
    stride: usize,
    count: usize,
}

impl Points {
    pub fn new(end: usize, points: impl Iterator<Item = usize>, limit: usize) -> Self {
        let mut stride = 1;
        let mut samples = Vec::new();
        let mut count = 0usize;
        let mut previous = None;
        for value in std::iter::once(0).chain(points).chain([end]) {
            if previous.is_some_and(|p| value <= p) || value > end { continue; }
            previous = Some(value);
            if count.is_multiple_of(stride) && samples.len() == limit.max(2) {
                stride *= 2;
                let mut i = 0;
                samples.retain(|_| { i += 1; i % 2 == 1 });
            }
            if count.is_multiple_of(stride) {
                if let Ok(value) = u32::try_from(value) { samples.push(value); }
            }
            count += 1;
        }
        Self { samples: samples.into_boxed_slice(), stride, count }
    }

    pub fn last(&self) -> usize { self.count - 1 }

    pub fn bytes(&self) -> usize { std::mem::size_of_val(&*self.samples) }

    pub fn at<I: Iterator<Item = usize>>(&self, n: usize, resume: impl FnOnce(usize) -> I) -> Option<usize> {
        if n >= self.count { return None; }
        let sample = (n / self.stride).min(self.samples.len()-1);
        let base = self.samples[sample] as usize;
        let distance = n - sample * self.stride;
        if distance == 0 { return Some(base); }
        resume(base).filter(|&p| p > base).nth(distance - 1)
    }

    pub fn before<I: Iterator<Item = usize>>(&self, position: usize, resume: impl FnOnce(usize) -> I) -> usize {
        let sample = self.samples.partition_point(|&offset| offset as usize <= position) - 1;
        let base = self.samples[sample] as usize;
        let index = sample * self.stride;
        if index == self.last() || self.stride == 1 && sample + 1 < self.samples.len() { return index; }
        index + resume(base).take_while(|&p| p <= position).filter(|&p| p > base).count()
    }
}

#[cfg(test)]
#[path = "../test/text_index.rs"]
mod tests;
