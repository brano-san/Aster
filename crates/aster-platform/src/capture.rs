pub fn bottom_up_rgba(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    if w == 0 || h == 0 { return rgb_rows(0, 0, &[], crc32); }
    let pixels = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4));
    if pixels != Some(rgba.len()) { return Vec::new(); }
    let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
    for y in (0..h as usize).rev() {
        raw.push(0);
        raw.extend(rgba[y * w as usize * 4..(y + 1) * w as usize * 4].chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
    }
    rgb_rows(w, h, &raw, crc32)
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &byte in data {
        c ^= byte as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

pub fn rgb_rows(w: u32, h: u32, raw: &[u8], crc: fn(&[u8]) -> u32) -> Vec<u8> {
    const ONE_BLACK_PIXEL: [u8; 4] = [0, 0, 0, 0];
    let (w, h, raw) = if w == 0 || h == 0 || raw.is_empty() { (1, 1, &ONE_BLACK_PIXEL[..]) } else { (w, h, raw) };
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(0xFFFF).collect();
    for (i, b) in blocks.iter().enumerate() {
        let n = b.len() as u16;
        z.push(u8::from(i + 1 == blocks.len()));
        z.extend(n.to_le_bytes());
        z.extend((!n).to_le_bytes());
        z.extend_from_slice(b);
    }
    let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), &x| ((a + x as u32) % 65521, (b + a + x as u32) % 65521));
    z.extend(((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        let body = [kind, data].concat();
        out.extend_from_slice(&body);
        out.extend(crc(&body).to_be_bytes());
    };
    chunk(b"IHDR", &[&w.to_be_bytes()[..], &h.to_be_bytes(), &[8, 2, 0, 0, 0]].concat());
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

#[cfg(test)]
#[path = "../test/capture.rs"]
mod tests;
