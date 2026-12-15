const fn hex_pairs() -> [[u8; 2]; 256] {
    let digits = b"0123456789abcdef";
    let mut pairs = [[0; 2]; 256];
    let mut i = 0;
    while i < 256 {
        pairs[i] = [digits[i >> 4], digits[i & 15]];
        i += 1;
    }
    pairs
}

const PAIRS: [[u8; 2]; 256] = hex_pairs();

fn width(offset: usize) -> usize {
    (usize::BITS - offset.leading_zeros()).div_ceil(4).max(8) as usize
}

pub struct HexDump {
    offset: usize,
}

impl HexDump {
    pub fn new() -> Self {
        Self { offset: 0 }
    }

    pub fn format(&mut self, data: &[u8]) -> String {
        let lines = data.len().div_ceil(16);
        let offsets = if self.offset.checked_add(data.len()).is_some_and(|end| width(end) == 8) {
            lines * 8
        } else {
            (0..lines).map(|i| width(self.offset.wrapping_add(i * 16))).sum()
        };
        let mut output = Vec::with_capacity(lines * 56 + offsets + data.len());
        for chunk in data.chunks(16) {
            let digits = width(self.offset);
            let mut prefix = [b'0'; 16];
            let mut offset = self.offset;
            for digit in prefix[..digits].iter_mut().rev() {
                *digit = b"0123456789abcdef"[offset & 15];
                offset >>= 4;
            }
            output.extend_from_slice(&prefix[..digits]);
            let mut row = [b' '; 72];
            row[52] = b'|';
            for (i, &byte) in chunk.iter().enumerate() {
                let pos = 2 + i * 3 + usize::from(i >= 8);
                row[pos..pos + 2].copy_from_slice(&PAIRS[byte as usize]);
                row[53 + i] = if (0x20..=0x7e).contains(&byte) { byte } else { b'.' };
            }
            let end = 53 + chunk.len();
            row[end..end + 3].copy_from_slice(b"|\r\n");
            output.extend_from_slice(&row[..end + 3]);
            self.offset = self.offset.wrapping_add(chunk.len());
        }
        String::from_utf8(output).unwrap()
    }
}

impl Default for HexDump {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "../test/hex.rs"]
mod tests;
