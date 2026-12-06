use crate::app::App;
use crate::i18n::{t, tf};
use std::fmt::Write;
use std::path::PathBuf;

pub struct Loaded {
    pub terminal: Box<aster_vt::Terminal>,
    pub mismatch: bool,
    pub fixture: bool,
}

pub enum Source {
    File { path: PathBuf, fixture: bool },
    Fixture(String),
}

pub fn escape(bytes: &[u8]) -> String {
    let mut text = String::new();
    for &byte in bytes {
        match byte {
            b'\\' => text.push_str("\\\\"),
            b'\r' => text.push_str("\\r"),
            b'\n' => text.push_str("\\n"),
            0x20..=0x7e => text.push(char::from(byte)),
            _ => { let _ = write!(text, "\\x{byte:02x}"); }
        }
    }
    if text.ends_with(' ') {
        let trailing = text.len() - text.trim_end_matches(' ').len();
        text.truncate(text.len() - trailing);
        for _ in 0..trailing { text.push_str("\\x20"); }
    }
    text
}

fn unescape(text: &str) -> Option<Vec<u8>> {
    let mut bytes = text.trim_end_matches(['\r', '\n', ' ', '\t']).bytes().filter(|b| !matches!(b, b'\r' | b'\n'));
    let mut output = Vec::new();
    while let Some(byte) = bytes.next() {
        output.push(match byte {
            b'\\' => match bytes.next()? {
                b'\\' => b'\\',
                b'r' => b'\r',
                b'n' => b'\n',
                b'x' => {
                    let hi = char::from(bytes.next()?).to_digit(16)?;
                    let lo = char::from(bytes.next()?).to_digit(16)?;
                    (hi * 16 + lo) as u8
                }
                _ => return None,
            },
            0x20..=0x7e => byte,
            _ => return None,
        });
    }
    Some(output)
}

impl App {
    pub(crate) fn paste_debug_output(&mut self, pane: crate::panes::PaneId, text: &str) {
        let Some(terminal) = self.terminal(pane) else { return };
        let Some(bytes) = unescape(text) else { return self.output_notice(t("Invalid escaped terminal output")); };
        terminal.lock().feed_replay(&bytes);
        self.dirty = true;
    }

    pub(crate) fn load_debug_output(&mut self, source: Source) {
        let size = self.focused_terminal().map(|t| t.lock().size()).unwrap_or_else(|| aster_vt::Size::new(80, 24));
        self.push(crate::app::Effect::LoadDebug { source, size, options: self.options() });
    }

    pub fn debug_view_ready(&mut self, result: Result<Loaded, String>) {
        match result {
            Ok(Loaded { terminal, mismatch, fixture }) => {
                self.open_viewer_tab(t("Terminal replay").to_owned(), "");
                if let Some(viewer) = self.focused_pane().and_then(|id| self.panes.get_mut(&id)) {
                    if mismatch { viewer.name = Some(t("Replay differs from the recorded screen").to_owned()); }
                    viewer.fixed_grid = fixture;
                    viewer.size = terminal.size();
                    *viewer.terminal.lock() = *terminal;
                }
            }
            Err(error) => self.output_notice(&tf("Could not load terminal replay: {error}", &[("error", &error)])),
        }
    }
}

#[cfg(test)]
#[path = "../test/debug_output.rs"]
mod tests;
