use aster_core::input::{Event, Key, Mods, MouseButton};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

type Pending = Arc<Mutex<Option<Frame>>>;

pub struct Capture {
    pending: Pending,
    wake: mpsc::SyncSender<()>,
}

impl Capture {
    pub fn start(first: Option<Frame>, mut publish: impl FnMut(Frame) -> bool + Send + 'static, finish: impl FnOnce(bool) + Send + 'static) -> std::io::Result<Self> {
        let ms = std::env::var("ASTER_CAPTURE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(4000);
        let (capture, ready) = Capture::queue();
        if let Some(frame) = first { capture.submit(frame.width, frame.height, frame.pixels); }
        let pending = capture.pending.clone();
        std::thread::Builder::new().name("aster-capture".into()).spawn(move || {
            let mut ok = false;
            write_frames(pending, ready, Duration::from_millis(ms), |frame| ok = publish(frame));
            finish(ok);
        })?;
        Ok(capture)
    }

    fn queue() -> (Self, mpsc::Receiver<()>) {
        let (wake, ready) = mpsc::sync_channel(1);
        (Self { pending: Pending::default(), wake }, ready)
    }

    pub fn submit(&self, width: u32, height: u32, pixels: Vec<u8>) {
        let old = self.pending.lock().unwrap().replace(Frame { width, height, pixels });
        drop(old);
        let _ = self.wake.try_send(());
    }
}

fn write_frames(pending: Pending, ready: mpsc::Receiver<()>, limit: Duration, mut write: impl FnMut(Frame)) {
    let start = Instant::now();
    loop {
        let remaining = limit.saturating_sub(start.elapsed());
        let finished = remaining.is_zero() || ready.recv_timeout(remaining).is_err();
        let frame = pending.lock().unwrap().take();
        if let Some(frame) = frame { write(frame); }
        if finished { break; }
    }
}

pub fn bottom_up_rgba(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    if w == 0 || h == 0 { return rgb_rows(0, 0, &[], crc32); }
    let pixels = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4));
    if pixels != Some(rgba.len()) { return Vec::new(); }
    let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
    for y in (0..h as usize).rev() {
        raw.push(0);
        raw.extend(rgba[y * w as usize * 4..(y + 1) * w as usize * 4].as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]));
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
    let blocks = raw.chunks(0xFFFF);
    let count = blocks.len();
    let mut out = Vec::with_capacity(63 + raw.len() + count * 5);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], crc: fn(&[u8]) -> u32, write: impl FnOnce(&mut Vec<u8>)) {
        let start = out.len();
        out.extend([0; 4]);
        out.extend_from_slice(kind);
        write(out);
        let len = (out.len() - start - 8) as u32;
        out[start..start + 4].copy_from_slice(&len.to_be_bytes());
        out.extend(crc(&out[start + 4..]).to_be_bytes());
    }
    chunk(&mut out, b"IHDR", crc, |out| {
        out.extend(w.to_be_bytes());
        out.extend(h.to_be_bytes());
        out.extend([8, 2, 0, 0, 0]);
    });
    chunk(&mut out, b"IDAT", crc, |out| {
        out.extend([0x78, 0x01]);
        for (i, block) in blocks.enumerate() {
            let n = block.len() as u16;
            out.push(u8::from(i + 1 == count));
            out.extend(n.to_le_bytes());
            out.extend((!n).to_le_bytes());
            out.extend_from_slice(block);
        }
        let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), &x| ((a + x as u32) % 65521, (b + a + x as u32) % 65521));
        out.extend(((b << 16) | a).to_be_bytes());
    });
    chunk(&mut out, b"IEND", crc, |_| {});
    out
}

pub fn steps(keys: &str) -> Vec<Vec<Event>> {
    let mut batches = Vec::new();
    let mut batch = Vec::new();
    for token in keys.split(';').filter(|s| !s.is_empty()) {
        if token == "Wait" {
            batches.push(std::mem::take(&mut batch));
        } else if let Some(text) = token.strip_prefix('\'') {
            batch.extend(text.chars().map(Event::Char));
        } else if token.contains('@') {
            batch.extend(capture_click(token));
        } else {
            let key = capture_key(token);
            let produced = match key {
                Event::Key { key: Key::Enter, mods, .. } if !mods.ctrl => Some('\r'),
                Event::Key { key: Key::Tab, .. } => Some('\t'),
                Event::Key { key: Key::Backspace, .. } => Some('\u{8}'),
                Event::Key { key: Key::Escape, .. } => Some('\u{1b}'),
                Event::Key { key: Key::Char(c), mods, .. } if mods.ctrl && c.is_ascii_alphabetic() => Some(((c as u8) & 0x1f) as char),
                _ => None,
            };
            batch.push(key);
            batch.extend(produced.map(Event::Char));
        }
    }
    batches.push(batch);
    batches
}

pub fn playback(keys: &str, mut post: impl FnMut(Vec<Event>) + Send + 'static) -> std::io::Result<Vec<Event>> {
    let mut batches = steps(keys).into_iter();
    let first = batches.next().unwrap_or_default();
    if !batches.as_slice().is_empty() {
        std::thread::Builder::new().name("aster-capture-input".into()).spawn(move || {
            for batch in batches {
                std::thread::sleep(Duration::from_millis(1500));
                post(batch);
            }
        })?;
    }
    Ok(first)
}

fn capture_click(text: &str) -> Vec<Event> {
    let Some((kind, at)) = text.split_once('@') else { return Vec::new() };
    let Some((x, y)) = at.split_once(',').and_then(|(x, y)| Some((x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?))) else { return Vec::new() };
    match kind {
        "Down" => return vec![Event::MouseMove { x, y }, Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 }],
        "Move" => return vec![Event::MouseMove { x, y }],
        "Up" => return vec![Event::MouseUp { x, y, button: MouseButton::Left }],
        _ => {}
    }
    let (button, clicks) = match kind {
        "RightClick" => (MouseButton::Right, 1),
        "MiddleClick" => (MouseButton::Middle, 1),
        "DoubleClick" => (MouseButton::Left, 2),
        _ => (MouseButton::Left, 1),
    };
    let mut events = vec![Event::MouseMove { x, y }];
    for n in 1..=clicks {
        events.push(Event::MouseDown { x, y, button, clicks: n });
        events.push(Event::MouseUp { x, y, button });
    }
    events
}

fn capture_key(text: &str) -> Event {
    let (mods, name) = text.rsplit_once('+').unwrap_or(("", text));
    let has = |m: &str| mods.split('+').any(|x| x.eq_ignore_ascii_case(m));
    let key = match name {
        "Up" => Key::Up,
        "Down" => Key::Down,
        "Left" => Key::Left,
        "Right" => Key::Right,
        "Enter" => Key::Enter,
        "Escape" => Key::Escape,
        "Tab" => Key::Tab,
        "Space" => Key::Space,
        "Backspace" => Key::Backspace,
        "Insert" => Key::Insert,
        "Delete" => Key::Delete,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        f if f.len() > 1 && f.starts_with('F') && f[1..].parse::<u8>().is_ok() => Key::F(f[1..].parse().unwrap_or(1)),
        _ => Key::Char(name.chars().next().unwrap_or(' ').to_ascii_uppercase()),
    };
    Event::Key { key, mods: Mods { ctrl: has("ctrl"), shift: has("shift"), alt: has("alt"), meta: false }, pressed: true }
}

#[cfg(test)]
#[path = "../test/capture.rs"]
mod tests;
