use std::io::{self, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

pub const THRESHOLD: usize = 64 * 1024;
const DEFAULT_CHARS: usize = THRESHOLD / 4;

struct State {
    stopped: Mutex<bool>,
    changed: Condvar,
    sent: AtomicUsize,
    finished: AtomicBool,
    total: usize,
}

pub(crate) struct Progress(Arc<State>);

impl Progress {
    pub fn fraction(&self) -> Option<f32> {
        (!self.0.finished.load(Ordering::Acquire)).then(|| self.0.sent.load(Ordering::Relaxed) as f32 / self.0.total.max(1) as f32)
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        *self.0.stopped.lock().unwrap() = true;
        self.0.changed.notify_all();
    }
}

pub(crate) struct Batch<'a> {
    text: &'a str,
    payload: Option<Arc<String>>,
    chars: usize,
    delay_ms: u32,
}

impl<'a> Batch<'a> {
    pub(crate) fn new(text: &'a str, chars: usize, delay_ms: u32) -> Self {
        Self { text, payload: None, chars, delay_ms }
    }

    pub(crate) fn send(&mut self, app: &mut crate::app::App, pane: crate::panes::PaneId) {
        if let Some(mode) = app.pane_paste_mode(pane) { self.send_with_mode(app, pane, mode); }
    }

    pub(crate) fn send_with_mode(&mut self, app: &mut crate::app::App, pane: crate::panes::PaneId, mode: aster_vt::TermMode) {
        if app.panes.get(&pane).is_none_or(|p| p.files_only) { return; }
        let trim = app.config.terminal.trim_whitespace_on_paste;
        let raw_controls = app.config.terminal.paste_raw_controls;
        let payload = self.payload.get_or_insert_with(|| Arc::new(crate::keys::paste_payload(self.text, trim, raw_controls)));
        if self.text.len() <= THRESHOLD && self.chars == 0 && self.delay_ms == 0 {
            let bytes = if mode.contains(aster_vt::TermMode::BRACKETED_PASTE) {
                format!("\x1b[200~{payload}\x1b[201~").into_bytes()
            } else { payload.as_bytes().to_vec() };
            return app.write(pane, bytes);
        }
        app.stream_shared_paste(pane, payload.clone(), mode.contains(aster_vt::TermMode::BRACKETED_PASTE), self.chars, self.delay_ms);
    }
}

pub struct PasteJob {
    pub(crate) remote_pane: Option<u32>,
    state: Arc<State>,
    text: Arc<String>,
    bracketed: bool,
    chunk: usize,
    delay: Duration,
}

fn chunk_end(text: &str, chars: usize, limit: usize) -> (usize, bool) {
    static MARK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"^\p{M}$").unwrap());
    let boundary = |at: usize| {
        if at == 0 || at == text.len() { return true; }
        let next = text[at..].chars().next().unwrap();
        next != '\u{200d}' && !text[..at].ends_with('\u{200d}') && !(next as u32 >= 0x300 && MARK.is_match(next.encode_utf8(&mut [0; 4])))
    };
    let mut end = limit.min(text.len());
    while !text.is_char_boundary(end) { end -= 1; }
    let cut = text[..end].char_indices().nth(chars).map_or(end, |(at, _)| at);
    if boundary(cut) { return (cut, true); }
    if let Some(at) = text[..cut].char_indices().rev().map(|(at, _)| at).take_while(|&at| at > 0).find(|&at| boundary(at)) {
        return (at, true);
    }
    let at = text[cut..end].char_indices().map(|(at, _)| cut + at).find(|&at| boundary(at)).unwrap_or(end);
    (at, boundary(at))
}

impl PasteJob {
    pub(crate) fn new(text: Arc<String>, bracketed: bool, chunk: usize, delay: Duration) -> (Self, Progress) {
        let state = Arc::new(State { stopped: Mutex::new(false), changed: Condvar::new(), sent: AtomicUsize::new(0), finished: AtomicBool::new(false), total: text.len() });
        (Self { remote_pane: None,state: state.clone(), text, bracketed, chunk: if chunk == 0 { DEFAULT_CHARS } else { chunk }, delay }, Progress(state))
    }

    fn write_to(&self,writer: &mut dyn Write,bytes: &[u8]) -> io::Result<()> {
        if let Some(id) = self.remote_pane { writer.write_all(&aster_vt::multiplexer::input(id,bytes)) } else { writer.write_all(bytes) }
    }

    pub fn send(&self, writer: &mut dyn Write) -> io::Result<()> {
        let state = &self.state;
        if *state.stopped.lock().unwrap() { return Ok(()); }
        if self.bracketed { self.write_to(writer,b"\x1b[200~")?; }
        let mut rest = self.text.as_str();
        while !rest.is_empty() && !*state.stopped.lock().unwrap() {
            let limit = if self.remote_pane.is_some() { DEFAULT_CHARS } else { THRESHOLD };
            let (end, complete) = chunk_end(rest, self.chunk, limit);
            if *state.stopped.lock().unwrap() { break; }
            self.write_to(writer, &rest.as_bytes()[..end])?;
            state.sent.fetch_add(end, Ordering::Relaxed);
            writer.flush()?;
            rest = &rest[end..];
            if complete && !rest.is_empty() && !self.delay.is_zero() {
                let stopped = state.stopped.lock().unwrap();
                drop(state.changed.wait_timeout_while(stopped, self.delay, |stopped| !*stopped).unwrap());
            }
        }
        if self.bracketed { self.write_to(writer,b"\x1b[201~")?; }
        writer.flush()
    }
}

impl Drop for PasteJob {
    fn drop(&mut self) { self.state.finished.store(true, Ordering::Release); }
}

#[cfg(test)]
#[path = "../test/paste_stream.rs"]
mod tests;
