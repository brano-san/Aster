use crate::bitmap::Bitmap;
use std::sync::atomic::{AtomicBool, Ordering};

const PIXELS: usize = 32 * 1024 * 1024;
const MAX_AXIS: usize = 32768;
const PALETTE: [u32; 16] = [0, 0x3333cc, 0xcc2121, 0x33cc33, 0xcc33cc, 0x33cccc, 0xcccc33, 0x878787,
    0x424242, 0x545499, 0x995454, 0x549954, 0x995499, 0x549999, 0x999954, 0xffffff];

fn number(data: &[u8], at: &mut usize) -> usize {
    let mut n = 0usize;
    while let Some(&v) = data.get(*at).filter(|v| v.is_ascii_digit()) {
        n = n.saturating_mul(10).saturating_add((v - b'0') as usize);
        *at += 1;
    }
    n
}

fn fields(data: &[u8], at: &mut usize) -> ([usize; 5], usize) {
    let mut values = [0; 5];
    let mut count = 0;
    loop {
        let value = number(data, at);
        if let Some(slot) = values.get_mut(count) { *slot = value; }
        count += 1;
        if data.get(*at) != Some(&b';') { break; }
        *at += 1;
    }
    (values, count)
}

fn rgb(mode: usize, a: usize, b: usize, c: usize) -> Option<[u8; 4]> {
    if mode == 2 { let [r,g,b] = [a,b,c].map(|n| ((n.min(100) * 255 + 50) / 100) as u8); return Some([r,g,b,255]); }
    if mode != 1 { return None; }
    let hue = ((a % 360 + 240) % 360) as f32 / 60.0;
    let l = b.min(100) as f32 / 100.0;
    let chroma = (1.0 - (2.0 * l - 1.0).abs()) * c.min(100) as f32 / 100.0;
    let x = chroma * (1.0 - (hue % 2.0 - 1.0).abs());
    let channels = match hue as u8 { 0 => [chroma,x,0.0], 1 => [x,chroma,0.0], 2 => [0.0,chroma,x], 3 => [0.0,x,chroma], 4 => [x,0.0,chroma], _ => [chroma,0.0,x] };
    let [r,g,b] = channels.map(|n| ((n + l - chroma / 2.0) * 255.0).round() as u8);
    Some([r,g,b,255])
}

fn walk(data: &[u8], cancel: &AtomicBool, mut paint: impl FnMut(usize, usize, usize, u8, [u8; 4])) -> Option<([u32; 2], [u8; 4])> {
    let mut background = None;
    let mut colors = [[0,0,0,255]; 256];
    for (slot, &v) in colors.iter_mut().zip(&PALETTE) { *slot = [(v >> 16) as u8,(v >> 8) as u8,v as u8,255]; }
    let (mut width, mut height, mut x, mut y, mut index, mut at) = (0usize,0usize,0usize,0usize,0usize,0usize);
    let mut budget = PIXELS * 4;
    while let Some(&op) = data.get(at) {
        if cancel.load(Ordering::Relaxed) { return None; }
        at += 1;
        match op {
            b'"' => { let (v, n) = fields(data, &mut at); if n >= 4 { width = width.max(v[2]); height = height.max(v[3]); } }
            b'#' => { let (v, n) = fields(data, &mut at); index = v[0].min(255); if n >= 5 { if let Some(color) = rgb(v[1],v[2],v[3],v[4]) { colors[index] = color; } } }
            b'$' => x = 0,
            b'-' => { x = 0; y = y.checked_add(6)?; }
            b'!' | b'?'..=b'~' => {
                let (count, bits) = if op == b'!' {
                    let n = number(data, &mut at).max(1);
                    let b = *data.get(at)?;
                    if !(b'?'..=b'~').contains(&b) { return None; }
                    at += 1;
                    (n, b - b'?')
                } else { (1, op - b'?') };
                let end = x.checked_add(count)?;
                if end > MAX_AXIS || y + 6 > MAX_AXIS { return None; }
                budget = budget.checked_sub(count.checked_mul(bits.count_ones() as usize)?)?;
                background.get_or_insert(colors[0]);
                paint(x,y,count,bits,colors[index]);
                x = end;
                width = width.max(x);
                height = height.max(y + 6);
            }
            _ => {}
        }
        if width > MAX_AXIS || height > MAX_AXIS || width.saturating_mul(height) > PIXELS { return None; }
    }
    (width > 0 && height > 0).then_some(([width as u32, height as u32],background.unwrap_or(colors[0])))
}

pub fn decode(data: &[u8], transparent: bool, cancel: &AtomicBool) -> Option<Bitmap> {
    let (size,background) = walk(data, cancel, |_,_,_,_,_| {})?;
    let [w,h] = size.map(|n| n as usize);
    let mut pixels = vec![0u8; w*h*4];
    if !transparent {
        for row in pixels.chunks_exact_mut(w*4) {
            if cancel.load(Ordering::Relaxed) { return None; }
            for p in row.as_chunks_mut::<4>().0 { p.copy_from_slice(&background); }
        }
    }
    walk(data, cancel, |x,y,count,bits,color| {
        for bit in 0..6 {
            if bits & (1 << bit) == 0 { continue; }
            let start = ((y+bit)*w+x)*4;
            for dest in pixels[start..start+count*4].as_chunks_mut::<4>().0 { dest.copy_from_slice(&color); }
        }
    })?;
    crate::bitmap::raw(size, pixels, true, cancel).ok()
}

#[cfg(test)]
#[path = "../test/sixel.rs"]
mod tests;
