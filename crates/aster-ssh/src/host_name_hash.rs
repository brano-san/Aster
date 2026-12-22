use russh::keys::ssh_key::known_hosts::HostPatterns;

const BLOCK: usize = 64;

pub(crate) fn matches(entry: &str, host: &str) -> bool {
    let Ok(HostPatterns::HashedName { salt, hash }) = entry.parse() else { return false };
    hmac_sha1(&salt, host.as_bytes()) == hash
}

fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20] {
    let mut block = [0; BLOCK];
    if key.len() > BLOCK { block[..20].copy_from_slice(&sha1(&[key])); } else { block[..key.len()].copy_from_slice(key); }
    let inner = sha1(&[&block.map(|b| b ^ 0x36), message]);
    sha1(&[&block.map(|b| b ^ 0x5c), &inner])
}

fn sha1(parts: &[&[u8]]) -> [u8; 20] {
    let mut data = parts.concat();
    let bits = data.len() as u64 * 8;
    data.push(0x80);
    while data.len() % BLOCK != BLOCK - 8 { data.push(0); }
    data.extend_from_slice(&bits.to_be_bytes());
    let mut state = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
    for chunk in data.as_chunks::<BLOCK>().0 {
        let mut words = [0u32; 80];
        for (word, bytes) in words.iter_mut().zip(chunk.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        for i in 16..80 { words[i] = (words[i - 3] ^ words[i - 8] ^ words[i - 14] ^ words[i - 16]).rotate_left(1); }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (i, word) in words.iter().enumerate() {
            let (mix, constant) = match i / 20 {
                0 => ((b & c) | (!b & d), 0x5a827999),
                1 => (b ^ c ^ d, 0x6ed9eba1),
                2 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6u32),
            };
            let next = a.rotate_left(5).wrapping_add(mix).wrapping_add(e).wrapping_add(constant).wrapping_add(*word);
            (a, b, c, d, e) = (next, a, b.rotate_left(30), c, d);
        }
        for (total, value) in state.iter_mut().zip([a, b, c, d, e]) { *total = total.wrapping_add(value); }
    }
    let mut digest = [0; 20];
    for (bytes, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state) { *bytes = word.to_be_bytes(); }
    digest
}

#[cfg(test)]
#[path = "../test/host_name_hash.rs"]
mod tests;
