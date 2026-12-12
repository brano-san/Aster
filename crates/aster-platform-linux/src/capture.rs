use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

struct Frame {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

type Pending = Arc<Mutex<Option<Frame>>>;

pub(super) struct Capture {
    pending: Pending,
    wake: mpsc::SyncSender<()>,
}

impl Capture {
    fn queue() -> (Self, mpsc::Receiver<()>) {
        let (wake, ready) = mpsc::sync_channel(1);
        (Self { pending: Pending::default(), wake }, ready)
    }

    pub(super) fn submit(&self, width: u32, height: u32, pixels: Vec<u8>) {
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

pub(super) fn current() -> Option<&'static Capture> {
    static CAPTURE: OnceLock<Option<Capture>> = OnceLock::new();
    CAPTURE.get_or_init(|| {
        let path = PathBuf::from(std::env::var_os("ASTER_CAPTURE")?);
        let ms = std::env::var("ASTER_CAPTURE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(4000);
        let (capture, ready) = Capture::queue();
        let pending = capture.pending.clone();
        let worker = std::thread::Builder::new().name("aster-capture".into()).spawn(move || {
            write_frames(pending, ready, Duration::from_millis(ms), |frame| {
                let png = aster_platform::capture::bottom_up_rgba(frame.width, frame.height, &frame.pixels);
                if let Err(error) = crate::desktop::replace(&path, &png) {
                    tracing::warn!("capture write failed: {error}");
                }
            });
            std::process::exit(0);
        });
        if let Err(error) = worker {
            tracing::warn!("capture unavailable: {error}");
            return None;
        }
        Some(capture)
    }).as_ref()
}

#[cfg(test)]
#[path = "../test/capture.rs"]
mod tests;
