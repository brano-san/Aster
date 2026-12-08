use super::Mask;

pub(super) fn braille(m: &mut Mask, code: u32) {
    let (dx, dy) = (m.w as f32 / 2.0, m.h as f32 / 4.0);
    let radius = dx.min(dy) * 0.39;
    for (bit, (col, row)) in [(0,0), (0,1), (0,2), (1,0), (1,1), (1,2), (0,3), (1,3)].into_iter().enumerate() {
        if code & (1 << bit) == 0 { continue; }
        let (cx, cy) = ((col as f32 + 0.5) * dx, (row as f32 + 0.5) * dy);
        m.shade(|x, y| radius + 0.5 - (x - cx).hypot(y - cy));
    }
}

fn grid(m: &mut Mask, rows: usize, bits: u8) {
    for i in 0..rows * 2 {
        if bits & (1 << i) == 0 { continue; }
        let (col, row) = (i % 2, i / 2);
        let x = |n: usize| (n * m.w) as f32 / 2.0;
        let y = |n: usize| (n * m.h) as f32 / rows as f32;
        m.fill(x(col), y(row), x(col + 1), y(row + 1), 255);
    }
}

pub(super) fn sextant(m: &mut Mask, code: u32) {
    let mut bits = (code - 0x1FB00 + 1) as u8;
    if bits >= 0b010101 { bits += 1; }
    if bits >= 0b101010 { bits += 1; }
    grid(m, 3, bits);
}

pub(super) fn octant(m: &mut Mask, code: u32) {
    grid(m, 4, OCTANTS[(code - 0x1CD00) as usize]);
}

fn wedge(m: &mut Mask, code: u32) {
    let (w, h) = (m.w as f32, m.h as f32);
    let index = (code - 0x1FB3C) as usize;
    let [x0, y0, x1, y1] = WEDGES[index % 22];
    let (x0, y0, x1, y1) = (f32::from(x0)*w/2.0, f32::from(y0)*h/3.0, f32::from(x1)*w/2.0, f32::from(y1)*h/3.0);
    let (dx, dy) = (x1-x0, y1-y0);
    let length = dx.hypot(dy);
    let inside = if index < 22 { 1.0 } else { -1.0 };
    m.shade(|x, y| 0.5 + inside * (dx*(y-y0) - dy*(x-x0)) / length);
}

fn quarters(m: &mut Mask, code: u32) {
    let (w, h) = (m.w as f32, m.h as f32);
    let side = (code - 0x1FB68) % 4;
    let complement = code < 0x1FB6C;
    m.shade(|x, y| {
        let nx = 2.0*x/w-1.0;
        let ny = 2.0*y/h-1.0;
        let d = match side { 0 => -nx-ny.abs(), 1 => -ny-nx.abs(), 2 => nx-ny.abs(), _ => ny-nx.abs() };
        0.5 + (if complement { -d } else { d }) * 0.5 / (1.0/w).hypot(1.0/h)
    });
}

fn fractions(m: &mut Mask, code: u32) {
    let mut horizontal = 0u8;
    let mut vertical = 0u8;
    match code {
        0x1FB70..=0x1FB75 => vertical = 2 << (code - 0x1FB70),
        0x1FB76..=0x1FB7B => horizontal = 2 << (code - 0x1FB76),
        0x1FB7C => { vertical = 1; horizontal = 128; }
        0x1FB7D => { vertical = 1; horizontal = 1; }
        0x1FB7E => { vertical = 128; horizontal = 1; }
        0x1FB7F => { vertical = 128; horizontal = 128; }
        0x1FB80 => horizontal = 0x81,
        0x1FB81 => horizontal = 0x95,
        0x1FB82..=0x1FB86 => horizontal = [3,7,31,63,127][(code-0x1FB82) as usize],
        _ => vertical = [3u8,7,31,63,127][(code-0x1FB87) as usize].reverse_bits(),
    }
    let (w, h) = (m.w as f32, m.h as f32);
    for i in 0..8 {
        let (a,b) = (i as f32 / 8.0, (i+1) as f32 / 8.0);
        if vertical & (1 << i) != 0 { m.fill(w*a,0.0,w*b,h,255); }
        if horizontal & (1 << i) != 0 { m.fill(0.0,h*a,w,h*b,255); }
    }
}

fn shading(m: &mut Mask, code: u32) {
    let (w, h) = (m.w as f32, m.h as f32);
    m.shade(|x,y| {
        let (u,v) = (x/w, y/h);
        let (col,row) = ((u*4.0) as i32, (v*8.0) as i32);
        let shade = (col+row)%2==0;
        let ink = match code {
            0x1FB8C => u < 0.5 && shade, 0x1FB8D => u >= 0.5 && shade,
            0x1FB8E => v < 0.5 && shade, 0x1FB8F => v >= 0.5 && shade,
            0x1FB90 | 0x1FB96 => !shade,
            0x1FB91 => v < 0.5 || !shade, 0x1FB92 => v >= 0.5 || !shade, 0x1FB94 => u >= 0.5 || !shade,
            0x1FB95 => shade, 0x1FB97 => row%2==0,
            0x1FB98 => (v*4.0-u*2.0).rem_euclid(1.0)<0.25, 0x1FB99 => (v*4.0+u*2.0).rem_euclid(1.0)<0.25,
            0x1FB9A => (v-0.5).abs() >= (u-0.5).abs(), 0x1FB9B => (v-0.5).abs() <= (u-0.5).abs(),
            0x1FB9C => u+v <= 1.0 && shade, 0x1FB9D => v <= u && shade,
            0x1FB9E => u+v >= 1.0 && shade, _ => v >= u && shade,
        };
        f32::from(u8::from(ink))
    });
}

fn diagonals(m: &mut Mask, code: u32, light: f32) {
    let (w,h) = (m.w as f32,m.h as f32);
    if code == 0x1FBAF {
        m.fill(0.0,(h-light)/2.0,w,(h+light)/2.0,255);
        m.fill((w-light)/2.0,h/4.0,(w+light)/2.0,3.0*h/4.0,255);
        return;
    }
    let sides = [1,2,4,8,5,10,12,3,9,6,14,13,11,7,15][(code-0x1FBA0) as usize];
    let edges = [((w/2.0,0.0),(0.0,h/2.0)),((w/2.0,0.0),(w,h/2.0)),((0.0,h/2.0),(w/2.0,h)),((w,h/2.0),(w/2.0,h))];
    for (i, ((a,b),(c,d))) in edges.into_iter().enumerate() {
        if sides & (1 << i) == 0 { continue; }
        let (dx,dy) = (c-a,d-b);
        m.shade(|x,y| {
            let t = (((x-a)*dx+(y-b)*dy)/(dx*dx+dy*dy)).clamp(0.0,1.0);
            light/2.0 + 0.5 - (x-a-t*dx).hypot(y-b-t*dy)
        });
    }
}

pub(super) fn legacy(m: &mut Mask, code: u32, light: f32) {
    match code {
        0x1FB3C..=0x1FB67 => wedge(m, code),
        0x1FB68..=0x1FB6F => quarters(m, code),
        0x1FB70..=0x1FB8B => fractions(m, code),
        0x1FB8C..=0x1FB9F => shading(m, code),
        _ => diagonals(m, code, light),
    }
}

const OCTANTS: [u8; 230] = [
    0x04, 0x06, 0x07, 0x08, 0x09, 0x0b, 0x0c, 0x0d, 0x0e, 0x10, 0x11, 0x12, 0x13, 0x15, 0x16, 0x17,
    0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27,
    0x29, 0x2a, 0x2b, 0x2c, 0x2d, 0x2e, 0x2f, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38,
    0x39, 0x3a, 0x3b, 0x3c, 0x3d, 0x3e, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a,
    0x4b, 0x4c, 0x4d, 0x4e, 0x4f, 0x51, 0x52, 0x53, 0x54, 0x56, 0x57, 0x58, 0x59, 0x5b, 0x5c, 0x5d,
    0x5e, 0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x6b, 0x6c, 0x6d, 0x6e,
    0x6f, 0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x7b, 0x7c, 0x7d, 0x7e,
    0x7f, 0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x8b, 0x8c, 0x8d, 0x8e, 0x8f,
    0x90, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0x9b, 0x9c, 0x9d, 0x9e, 0x9f,
    0xa1, 0xa2, 0xa3, 0xa4, 0xa6, 0xa7, 0xa8, 0xa9, 0xab, 0xac, 0xad, 0xae, 0xb0, 0xb1, 0xb2, 0xb3,
    0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xbb, 0xbc, 0xbd, 0xbe, 0xbf, 0xc1, 0xc2, 0xc3, 0xc4,
    0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xcb, 0xcc, 0xcd, 0xce, 0xcf, 0xd0, 0xd1, 0xd2, 0xd3, 0xd4,
    0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xdb, 0xdc, 0xdd, 0xde, 0xdf, 0xe0, 0xe1, 0xe2, 0xe3, 0xe4,
    0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xeb, 0xec, 0xed, 0xee, 0xef, 0xf1, 0xf2, 0xf3, 0xf4, 0xf6,
    0xf7, 0xf8, 0xf9, 0xfb, 0xfd, 0xfe,
];

const WEDGES: [[u8; 4]; 22] = [
    [0, 2, 1, 3], [0, 2, 2, 3], [0, 1, 1, 3], [0, 1, 2, 3],
    [0, 0, 1, 3], [0, 1, 1, 0], [0, 1, 2, 0], [0, 2, 1, 0],
    [0, 2, 2, 0], [0, 3, 1, 0], [0, 2, 2, 1], [1, 3, 2, 2],
    [0, 3, 2, 2], [1, 3, 2, 1], [0, 3, 2, 1], [1, 3, 2, 0],
    [1, 0, 2, 1], [0, 0, 2, 1], [1, 0, 2, 2], [0, 0, 2, 2],
    [1, 0, 2, 3], [0, 1, 2, 2],
];
