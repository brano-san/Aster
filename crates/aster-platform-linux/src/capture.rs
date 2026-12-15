use aster_platform::capture::{Capture, Frame};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn publish(path: &Path, frame: Frame) -> std::io::Result<()> {
    let png = aster_platform::capture::bottom_up_rgba(frame.width, frame.height, &frame.pixels);
    crate::desktop::replace(path, &png)
}

pub(super) fn current() -> Option<&'static Capture> {
    static CAPTURE: OnceLock<Option<Capture>> = OnceLock::new();
    CAPTURE.get_or_init(|| {
        let path = PathBuf::from(std::env::var_os("ASTER_CAPTURE")?);
        Capture::start(None, move |frame| {
            publish(&path, frame).inspect_err(|error| tracing::warn!("capture write failed: {error}")).is_ok()
        }, |ok| std::process::exit(i32::from(!ok)))
            .inspect_err(|error| tracing::warn!("capture unavailable: {error}")).ok()
    }).as_ref()
}

#[cfg(test)]
#[path = "../test/capture.rs"]
mod tests;
