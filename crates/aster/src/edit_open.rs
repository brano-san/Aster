use aster_platform::Platform;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};

const HEAD: u64 = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Program { Configured, Text, Associated }

fn programs(configured: bool, text: bool, executable: bool) -> &'static [Program] {
    match (configured, text, executable) {
        (true, ..) => &[Program::Configured],
        (_, true, true) => &[Program::Text],
        (_, true, false) => &[Program::Text, Program::Associated],
        (_, false, true) => &[],
        (_, false, false) => &[Program::Associated],
    }
}

fn is_text(head: &[u8]) -> bool {
    head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]) || !(head.contains(&0) || head.starts_with(b"%PDF-"))
}

fn starts_as_text(path: &Path) -> io::Result<bool> {
    let mut head = Vec::new();
    std::fs::File::open(path)?.take(HEAD).read_to_end(&mut head)?;
    Ok(is_text(&head))
}

pub fn open<P: Platform>(copy: PathBuf, template: String, done: impl FnOnce(io::Result<()>, bool) + Send + 'static) {
    let waiting = Arc::new(Mutex::new(Some(done)));
    let editor = Arc::new(AtomicBool::new(false));
    let (handed, running) = (waiting.clone(), editor.clone());
    aster_platform::open_queue::launch(move || {
        let path = copy.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        let mut configured = crate::output_path::configured_editor::<P>(path, None, &template);
        for program in programs(configured.is_some(), starts_as_text(&copy)?, P::executable_type(&copy)) {
            let child = match program {
                Program::Configured => configured.take().map(|mut command| aster_platform::spawn_lock::spawn(&mut command)).transpose()?,
                Program::Text => crate::output_path::open_text_editor::<P>(path),
                Program::Associated => {
                    let done = handed.lock().unwrap().take();
                    if let Some(done) = done { P::open_with(path, Box::new(move |result| done(result, false))); }
                    return Ok(None);
                }
            };
            if child.is_some() {
                running.store(true, Ordering::Release);
                return Ok(child);
            }
        }
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "the file type can run programs and there is no text editor for it"))
    }, Box::new(move |result| {
        let done = waiting.lock().unwrap().take();
        if let Some(done) = done { done(result, editor.load(Ordering::Acquire)); }
    }));
}

#[cfg(test)]
#[path = "../test/edit_open.rs"]
mod tests;
