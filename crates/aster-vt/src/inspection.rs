use crate::fixture::{FixtureError, Recording};
use crate::Terminal;
use std::collections::VecDeque;

const MAX_EVENTS: usize = 500;

#[derive(Default)]
pub(crate) struct Inspection {
    events: VecDeque<String>,
    capture: Option<Recording>,
    running: bool,
    clean: Cleaner,
    secret_line: bool,
}

#[derive(Default)]
struct Cleaner {
    prefix: u8,
    clipboard: bool,
    escape: bool,
}

impl Cleaner {
    fn feed(&mut self, data: &[u8], out: &mut Vec<u8>) {
        for &b in data {
            if self.clipboard {
                if self.escape {
                    self.escape = false;
                    self.clipboard = false;
                    out.push(27);
                    self.prefix = 1;
                } else {
                    if matches!(b, 7 | 0x18 | 0x1a) { out.push(b); self.clipboard = false; }
                    self.escape = b == 27;
                    continue;
                }
            }
            out.push(b);
            self.prefix = match (self.prefix, b) {
                (_, 27) => 1,
                (1, b']') => 2,
                (1, 0..=23 | 25 | 28..=31 | 127..=255) => 1,
                (2..=4, 0..=6 | 8..=23 | 25 | 28..=31) => self.prefix,
                (2, b'0') => 2,
                (2, b'5') => 3,
                (3, b'2') => 4,
                (4, b';') => {
                    out.extend_from_slice(b";<clipboard>");
                    self.clipboard = true;
                    self.escape = false;
                    0
                }
                _ => 0,
            };
        }
    }
}

pub(crate) fn preview(text: &str, protected: Option<&crate::protected_output::ProtectedOutput>) -> String {
    let clean = protected.map(|p| p.clean_text(text));
    clean.as_deref().unwrap_or(text).chars().filter(|c| !c.is_control()).take(60).collect()
}

impl Inspection {
    pub(crate) fn event(&mut self, description: String) {
        if self.events.len() == MAX_EVENTS { self.events.pop_front(); }
        self.events.push_back(description);
    }

    pub(crate) fn osc(&mut self, data: &[u8], protected: Option<&crate::protected_output::ProtectedOutput>) {
        let mut fields = data.splitn(2, |&b| b == b';');
        let number = String::from_utf8_lossy(fields.next().unwrap_or_default());
        let Ok(number) = number.parse::<u32>() else { return };
        let text = if number == 52 { "<clipboard>".into() } else { preview(&String::from_utf8_lossy(fields.next().unwrap_or_default()), protected) };
        self.event(format!("OSC {number} {text}"));
    }

    pub(crate) fn output(&mut self, data: &[u8]) {
        if !self.running { return; }
        let capture = self.capture.as_mut().expect("active inspection recording");
        let data = if self.secret_line {
            let Some(end) = data.iter().position(|&b| b == b'\n') else { return };
            self.secret_line = false;
            &data[end..]
        } else { data };
        let mut cleaned = Vec::with_capacity(data.len());
        self.clean.feed(data, &mut cleaned);
        capture.output(&cleaned, false);
    }
}

impl Terminal {
    pub fn inspect(&mut self, enabled: bool) {
        if enabled { self.inspection.get_or_insert_with(Default::default); } else { self.inspection = None; }
    }

    pub fn inspection_log(&self) -> impl Iterator<Item = &str> {
        self.inspection.iter().flat_map(|i| i.events.iter().map(String::as_str))
    }

    pub fn inspecting_recording(&self) -> bool { self.inspection.as_ref().is_some_and(|i| i.running) }

    pub fn toggle_inspection_recording(&mut self) {
        let Some(trace) = self.inspection.as_mut() else { return };
        if trace.running && !trace.secret_line && !trace.clean.clipboard {
            let tail = self.protected_output.as_ref().map_or_else(Vec::new, |p| p.final_tail());
            trace.output(&tail);
        }
        trace.running = !trace.running;
        if trace.running {
            trace.capture = Some(Recording::new(self.size, self.options.clone()));
            let prefix = self.graphics_stream.osc_prefix().max(u8::from(self.envelope.escape_pending()));
            trace.clean = Cleaner { prefix, clipboard: self.envelope.active() || self.sniffer.in_osc(), escape: false };
            trace.secret_line = false;
        }
        self.bump();
    }

    pub fn inspection_secret_input(&mut self) {
        if let Some(trace) = self.inspection.as_mut().filter(|trace| trace.running && !trace.secret_line) {
            trace.secret_line = true;
            trace.capture.as_mut().expect("active inspection recording").output(b"<secret>", false);
        }
    }

    pub fn inspection_recording(&self) -> Result<Vec<u8>, FixtureError> {
        let trace = self.inspection.as_ref().ok_or(FixtureError::Inactive)?;
        let mut bytes = trace.capture.as_ref().ok_or(FixtureError::Inactive)?.output_bytes()?;
        if trace.running && !trace.secret_line && !trace.clean.clipboard { bytes.extend(self.diagnostic_tail()); }
        Ok(bytes)
    }
}

#[cfg(test)]
#[path = "../test/inspection.rs"]
mod tests;
