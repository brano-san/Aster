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
    encode(w, h, Rows::BottomUpRgba(rgba)).unwrap_or_default()
}

pub fn top_down_bgra(w: u32, h: u32, bgra: &[u8]) -> std::io::Result<Vec<u8>> {
    encode(w, h, Rows::TopDownBgra(bgra))
}

pub fn rgb_rows(w: u32, h: u32, raw: &[u8], _crc: fn(&[u8]) -> u32) -> Vec<u8> {
    encode(w, h, Rows::Rgb(raw)).unwrap_or_default()
}

#[derive(Clone, Copy)]
enum Rows<'a> {
    BottomUpRgba(&'a [u8]),
    TopDownBgra(&'a [u8]),
    Rgb(&'a [u8]),
}

fn encode(w: u32, h: u32, rows: Rows<'_>) -> std::io::Result<Vec<u8>> {
    use std::io::ErrorKind::InvalidInput;
    let (w, h, rows) = if w == 0 || h == 0 { (1, 1, Rows::Rgb(&[0; 4])) } else { (w, h, rows) };
    let width = w as usize;
    let stride = width.checked_mul(3).and_then(|n| n.checked_add(1)).ok_or(InvalidInput)?;
    let size = stride.checked_mul(h as usize).ok_or(InvalidInput)?;
    let complete = match rows {
        Rows::Rgb(raw) => raw.len() == size,
        Rows::BottomUpRgba(data) | Rows::TopDownBgra(data) => width.checked_mul(4).and_then(|n| n.checked_mul(h as usize)) == Some(data.len()),
    };
    if !complete { return Err(InvalidInput.into()); }
    let mut out = Vec::new();
    out.try_reserve_exact(size.saturating_add(size / 100).saturating_add(128)).map_err(std::io::Error::other)?;
    write_png(&mut out, w, h, rows)?;
    Ok(out)
}

fn write_png(out: impl std::io::Write, w: u32, h: u32, rows: Rows<'_>) -> std::io::Result<()> {
    use std::io::Write;
    let mut encoder = png::Encoder::new(out, w, h);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_compression(png::Compression::NoCompression);
    encoder.set_filter(png::Filter::NoFilter);
    let mut writer = encoder.write_header()?;
    let mut stream = writer.stream_writer_with_size(64 * 1024)?;
    let width = w as usize;
    match rows {
        Rows::Rgb(raw) => {
            for row in raw.chunks_exact(width * 3 + 1) {
                if row[0] != 0 { return Err(std::io::ErrorKind::InvalidInput.into()); }
                stream.write_all(&row[1..])?;
            }
        }
        Rows::BottomUpRgba(data) | Rows::TopDownBgra(data) => {
            let mut rgb = Vec::with_capacity(width * 3);
            let mut input = data.chunks_exact(width * 4);
            for _ in 0..h {
                rgb.clear();
                match rows {
                    Rows::BottomUpRgba(_) => rgb.extend(input.next_back().unwrap().as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]])),
                    Rows::TopDownBgra(_) => rgb.extend(input.next().unwrap().as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]])),
                    Rows::Rgb(_) => unreachable!(),
                }
                stream.write_all(&rgb)?;
            }
        }
    }
    stream.finish()?;
    writer.finish()?;
    Ok(())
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
