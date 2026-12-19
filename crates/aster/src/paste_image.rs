use aster_platform::{ClipboardData, MAX_CLIPBOARD_IMAGE};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use crate::byte_credit::Credit;

pub enum Content { Text(String, Credit), Image(Prepared) }

fn reserve_text(text: String, used: &Arc<AtomicUsize>) -> io::Result<Content> {
    let credit = Credit::reserve(used, text.capacity(), MAX_PENDING_TEXT).ok_or(io::ErrorKind::ResourceBusy)?;
    Ok(Content::Text(text, credit))
}

type Admission = Arc<std::sync::Mutex<Option<crossbeam_channel::Sender<Job>>>>;

type Cleanup = crossbeam_channel::Sender<PathBuf>;

pub struct Prepared {
    path: Option<PathBuf>,
    cleanup: Cleanup,
}

impl Prepared {
    fn new(path: PathBuf, cleanup: Cleanup) -> Self { Self { path: Some(path), cleanup } }

    fn claim(mut self) -> PathBuf { self.path.take().unwrap() }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() { let _ = self.cleanup.send(path); }
    }
}

fn discard(path: PathBuf) {
    if path.parent().is_some_and(|p| check_directory(p).is_ok()) {
        if let Err(error) = fs::remove_file(path) {
            if error.kind() != io::ErrorKind::NotFound { tracing::warn!("failed to remove cancelled paste: {error}"); }
        }
    }
}

fn invalid() -> io::Error { io::Error::new(io::ErrorKind::InvalidData, "invalid clipboard image") }

fn word(bytes: &[u8], at: usize) -> io::Result<u32> {
    Ok(u32::from_le_bytes(bytes.get(at..at+4).ok_or_else(invalid)?.try_into().unwrap()))
}

fn channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 { return 255; }
    let shift = mask.trailing_zeros();
    let max = u64::from(mask >> shift);
    ((u64::from((pixel & mask) >> shift) * 255 + max / 2) / max) as u8
}

fn dib_rgba(bytes: &[u8]) -> io::Result<(u32, u32, Vec<u8>)> {
    let header = word(bytes, 0)? as usize;
    if !matches!(header, 40 | 52 | 56 | 108 | 124) || bytes.len() < header { return Err(invalid()); }
    let (width, height) = (word(bytes, 4)? as i32, word(bytes, 8)? as i32);
    let dimensions = word(bytes, 12)?;
    let bpp = dimensions >> 16;
    let compression = word(bytes, 16)?;
    if width <= 0 || height == 0 || dimensions as u16 != 1 || !matches!((bpp, compression), (24 | 32, 0) | (32, 3 | 6)) { return Err(invalid()); }
    let bottom_up = height > 0;
    let (width, height) = (width as u32, height.unsigned_abs());
    let size = u64::from(width) * u64::from(height) * 4;
    if size > MAX_CLIPBOARD_IMAGE as u64 { return Err(invalid()); }
    let mut offset = header;
    let masks = if compression == 0 { [0xff0000, 0xff00, 0xff, 0] } else {
        let alpha = if header >= 56 || compression == 6 { word(bytes, 52)? } else { 0 };
        if header == 40 { offset += if compression == 6 { 16 } else { 12 }; }
        let masks = [word(bytes, 40)?, word(bytes, 44)?, word(bytes, 48)?, alpha];
        if masks[..3].contains(&0) { return Err(invalid()); }
        let mut used = 0;
        for mask in masks.into_iter().filter(|&m| m != 0) {
            let bits = mask >> mask.trailing_zeros();
            if bits & bits.wrapping_add(1) != 0 || used & mask != 0 { return Err(invalid()); }
            used |= mask;
        }
        masks
    };
    offset = offset.checked_add((word(bytes, 32)? as usize).checked_mul(4).ok_or_else(invalid)?).ok_or_else(invalid)?;
    if header == 124 && word(bytes, 112)? as usize == offset {
        offset = offset.checked_add(word(bytes, 116)? as usize).ok_or_else(invalid)?;
    }
    let step = (bpp / 8) as usize;
    let stride = (width as usize * step).next_multiple_of(4);
    let source = bytes.get(offset..).and_then(|b| b.get(..stride * height as usize)).ok_or_else(invalid)?;
    let mut out = Vec::with_capacity(size as usize);
    for y in 0..height as usize {
        let row = if bottom_up { height as usize - 1 - y } else { y };
        for px in source[row*stride..row*stride+width as usize*step].chunks_exact(step) {
            let pixel = u32::from_le_bytes([px[0], px[1], px[2], px.get(3).copied().unwrap_or(0)]);
            out.extend(masks.map(|m| channel(pixel, m)));
        }
    }
    Ok((width, height, out))
}

fn png_from_dib(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let (w, h, rgba) = dib_rgba(bytes)?;
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&rgba)?;
    writer.finish()?;
    Ok(out)
}

fn validate_png(bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > MAX_CLIPBOARD_IMAGE { return Err(invalid()); }
    let mut reader = png::Decoder::new(io::Cursor::new(bytes)).read_info()?;
    let size = reader.output_buffer_size().filter(|&size| size <= MAX_CLIPBOARD_IMAGE).ok_or_else(invalid)?;
    reader.next_frame(&mut vec![0; size])?;
    Ok(())
}

fn directory() -> PathBuf {
    #[cfg(target_os = "linux")]
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| PathBuf::from("/tmp"));
    #[cfg(not(target_os = "linux"))]
    let base = std::env::temp_dir();
    base.join("aster-paste")
}

fn check_directory(dir: &Path) -> io::Result<()> {
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() { return Err(io::Error::other("invalid paste directory")); }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 || meta.uid() != fs::metadata("/proc/self")?.uid() { return Err(io::Error::other("paste directory is not private")); }
    }
    Ok(())
}

fn reserve(dir: &Path, time: SystemTime) -> io::Result<(PathBuf, File)> {
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(dir)
    };
    #[cfg(not(unix))]
    let created = fs::create_dir(dir);
    if let Err(e) = created {
        if e.kind() != io::ErrorKind::AlreadyExists { return Err(e); }
    }
    check_directory(dir)?;
    let timestamp = time.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    for serial in 0..1000 {
        let path = dir.join(format!("aster-paste-{}.png", timestamp + serial));
        use aster_platform::Platform;
        match crate::Native::create_private_file(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("could not reserve an image file"))
}

const MAX_PENDING: usize = 32;
const MAX_PENDING_TEXT: usize = 64 * 1024 * 1024;
type PasteTarget = aster_core::input::PasteTarget;
type Destination = (aster_core::panes::PaneId, u64);
type ResultSlot = (PasteTarget, Option<io::Result<Content>>);

#[derive(Default)]
pub struct Order {
    destination: Option<Destination>,
    pending: std::collections::VecDeque<ResultSlot>,
    bytes: usize,
}

fn size(result: &io::Result<Content>) -> usize {
    match result { Ok(Content::Text(text, _)) => text.capacity(), _ => 0 }
}

impl Order {
    pub fn first(&self) -> Option<PasteTarget> { self.pending.front().map(|(target, _)| *target) }

    pub fn begin(&mut self, destination: Destination, target: PasteTarget) -> bool {
        if self.destination != Some(destination) {
            self.destination = Some(destination);
            self.pending.clear();
            self.bytes = 0;
        }
        if self.pending.len() >= MAX_PENDING { return false; }
        self.pending.push_back((target, None));
        true
    }

    pub fn complete(&mut self, target: PasteTarget, mut result: io::Result<Content>, mut deliver: impl FnMut(PasteTarget, io::Result<Content>)) {
        let immediately = self.pending.front().is_some_and(|(t, _)| *t == target);
        let Some((_, slot)) = self.pending.iter_mut().find(|(t, _)| *t == target) else { return };
        if slot.is_some() { return; }
        if !immediately && size(&result) > MAX_PENDING_TEXT - self.bytes {
            result = Err(io::ErrorKind::ResourceBusy.into());
        }
        self.bytes += size(&result);
        *slot = Some(result);
        while self.pending.front().is_some_and(|(_, result)| result.is_some()) {
            let (target, result) = self.pending.pop_front().unwrap();
            let result = result.unwrap();
            self.bytes -= size(&result);
            deliver(target, result);
        }
    }
}

pub fn deliver(app: &mut aster_core::app::App, target: PasteTarget, result: io::Result<Content>) {
    match result {
        Ok(Content::Text(text, _credit)) => app.on_event(target.event(text)),
        Ok(Content::Image(local)) => {
            let path = if app.wants_clipboard_image(target) { Ok(local.claim()) } else { Err(io::ErrorKind::Interrupted.into()) };
            app.clipboard_image(target, path);
        }
        Err(e) if e.kind() == io::ErrorKind::ResourceBusy => app.clipboard_failed(target, &e),
        Err(e) if app.wants_clipboard_image(target) => app.clipboard_image(target, Err(e)),
        Err(e) => app.clipboard_failed(target, &e),
    }
}

type Reply = Box<dyn FnOnce(io::Result<Content>) + Send>;

type Job = (ClipboardData, Cleanup, Reply);

#[derive(Clone)]
pub struct Worker {
    jobs: Admission,
    text_bytes: Arc<AtomicUsize>,
    cleanup: Cleanup,
}

pub struct Shutdown {
    jobs: Admission,
    thread: std::thread::JoinHandle<()>,
}

impl Shutdown {
    fn close(&self) { self.jobs.lock().unwrap().take(); }

    pub fn finish(self) {
        self.close();
        if self.thread.join().is_err() { tracing::error!("paste image worker stopped unexpectedly"); }
    }
}

fn work(rx: crossbeam_channel::Receiver<Job>, discarded: crossbeam_channel::Receiver<PathBuf>,
        jobs: &std::sync::Weak<std::sync::Mutex<Option<crossbeam_channel::Sender<Job>>>>) {
    loop {
        crossbeam_channel::select! {
            recv(rx) -> job => match job {
                Ok((data, cleanup, done)) => {
                    let closed = jobs.upgrade().is_none_or(|pending| pending.lock().unwrap().is_none());
                    if closed { done(Err(io::ErrorKind::Interrupted.into())); }
                    else { done(prepare(data, cleanup)); }
                }
                Err(_) => break,
            },
            recv(discarded) -> path => match path {
                Ok(path) => discard(path),
                Err(_) => break,
            },
        }
    }
    for path in discarded.try_iter() { discard(path); }
}

impl Worker {
    pub fn start(init: impl FnOnce() + Send + 'static) -> io::Result<(Self, Shutdown)> {
        let (jobs, rx) = crossbeam_channel::bounded(1);
        let (cleanup, discarded) = crossbeam_channel::unbounded();
        let jobs = Arc::new(std::sync::Mutex::new(Some(jobs)));
        let admission = Arc::downgrade(&jobs);
        let thread = std::thread::Builder::new().name("aster-paste-image".into()).spawn(move || {
            init();
            work(rx, discarded, &admission);
        })?;
        Ok((Self { jobs: jobs.clone(), cleanup, text_bytes: Default::default() }, Shutdown { jobs, thread }))
    }

    pub fn submit(&self, data: io::Result<ClipboardData>, done: impl FnOnce(io::Result<Content>) + Send + 'static) {
        match data {
            Ok(image @ (ClipboardData::Png(_) | ClipboardData::Dib(_))) => {
                let pending = self.jobs.lock().unwrap();
                let Some(sender) = pending.as_ref() else { drop(pending); return done(Err(io::ErrorKind::Interrupted.into())); };
                let result = sender.try_send((image, self.cleanup.clone(), Box::new(done)));
                drop(pending);
                if let Err(error) = result {
                    let (_, _, done) = error.into_inner();
                    done(Err(io::Error::new(io::ErrorKind::ResourceBusy, "clipboard image worker busy")));
                }
            }
            Ok(ClipboardData::ReservedText(value, credit)) => done(Ok(Content::Text(value, credit))),
            Ok(ClipboardData::Text(value)) => done(reserve_text(value, &self.text_bytes)),
            Err(error) => done(Err(error)),
        }
    }
}

fn prepare(data: ClipboardData, cleanup: Cleanup) -> io::Result<Content> {
    let png = match data {
        ClipboardData::Text(_) | ClipboardData::ReservedText(..) => unreachable!(),
        ClipboardData::Png(bytes) => { validate_png(&bytes)?; bytes }
        ClipboardData::Dib(bytes) => png_from_dib(&bytes)?,
    };
    let (path, mut file) = reserve(&directory(), SystemTime::now())?;
    if let Err(e) = file.write_all(&png).and_then(|()| file.flush()) {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(e);
    }
    Ok(Content::Image(Prepared::new(path, cleanup)))
}

fn expired(name: &str, modified: SystemTime, now: SystemTime) -> bool {
    name.strip_prefix("aster-paste-").and_then(|n| n.strip_suffix(".png")).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        && now.duration_since(modified).is_ok_and(|age| age > Duration::from_secs(86400))
}

pub fn cleanup() {
    let dir = directory();
    if check_directory(&dir).is_err() { return; }
    let now = SystemTime::now();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.path().symlink_metadata() {
                if meta.is_file() && meta.modified().is_ok_and(|m| expired(&entry.file_name().to_string_lossy(), m, now)) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../test/paste_image.rs"]
mod tests;
