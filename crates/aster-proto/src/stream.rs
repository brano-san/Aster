use crate::hex::HexDump;
pub use crate::line_editor::Echo;
use crate::input::{map_backspace, Backspace, InputMode, InputProcessor, Processed};
use crate::newline::{NewlineConverter, Newlines};
use crate::scripts::{Script, ScriptRunner};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamOptions {
    pub input: InputMode,
    pub hex_output: bool,
    pub timestamps: bool,
    pub newlines_in: Newlines,
    pub newlines_out: Newlines,
    pub backspace: Backspace,
    pub login: Vec<Script>,
}

impl StreamOptions {
    pub fn is_plain(&self) -> bool {
        matches!(self.backspace, Backspace::Backspace | Backspace::CtrlQuestion)
            && *self == Self { backspace: self.backspace, ..Self::default() }
    }
}

pub struct Outgoing {
    backspace: Backspace,
    input: Processor,
    newlines: NewlineConverter,
}

enum Processor { Direct(InputProcessor), Line(crate::line_editor::Editor) }

impl Outgoing {
    pub fn new(options: &StreamOptions) -> Self {
        Self {
            backspace: options.backspace,
            input: match options.input {
                InputMode::Readline | InputMode::ReadlineHex => Processor::Line(crate::line_editor::Editor::new(options.input == InputMode::ReadlineHex)),
                mode => Processor::Direct(InputProcessor::new(mode)),
            },
            newlines: NewlineConverter::new(options.newlines_out),
        }
    }

    pub fn prompt(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        if let Processor::Line(editor) = &self.input { editor.draw(&mut bytes); }
        bytes
    }

    pub fn device_output(&mut self, bytes: Vec<u8>, width: fn(char) -> usize) -> Vec<u8> {
        match &mut self.input { Processor::Line(editor) => editor.device_output(bytes, width), Processor::Direct(_) => bytes }
    }

    pub fn device_echo(&mut self, bytes: Vec<u8>, width: fn(char) -> usize) -> Echo {
        match &mut self.input { Processor::Line(editor) => editor.device_echo(bytes, width), Processor::Direct(_) => Echo::plain(bytes) }
    }

    pub fn feed_echo(&mut self, keys: &[u8]) -> (Vec<u8>, Echo) {
        if let Processor::Line(editor) = &mut self.input {
            let (send, echo) = editor.feed_echo(keys);
            (self.newlines.convert_owned(send), echo)
        } else {
            let Processed { send, echo } = self.feed(keys);
            (send, Echo::plain(echo))
        }
    }

    pub fn feed(&mut self, keys: &[u8]) -> Processed {
        match &mut self.input {
            Processor::Direct(input) => {
                if matches!(self.backspace, Backspace::CtrlH | Backspace::Delete) && keys.contains(&0x7f) {
                    let mapped = map_backspace(keys, self.backspace);
                    Processed { echo: input.echo_only(&mapped), send: self.newlines.convert_owned(mapped) }
                } else {
                    Processed { echo: input.echo_only(keys), send: self.newlines.convert(keys) }
                }
            }
            Processor::Line(editor) => {
                let Processed { send, echo } = editor.feed(keys);
                Processed { send: self.newlines.convert_owned(send), echo }
            }
        }
    }

    pub fn protected_input(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.newlines.convert(bytes)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Received {
    pub display: Vec<u8>,
    pub reply: Vec<u8>,
}

pub struct Incoming {
    newlines: NewlineConverter,
    hex: Option<HexDump>,
    timestamps: bool,
    line_start: bool,
    after_cr: bool,
    login: Option<ScriptRunner>,
}

impl Incoming {
    pub fn new(options: &StreamOptions) -> (Self, Option<String>) {
        let (login, error) = if options.login.is_empty() {
            (None, None)
        } else {
            match ScriptRunner::new(options.login.clone()) {
                Ok(runner) => (Some(runner), None),
                Err(error) => (None, Some(error)),
            }
        };
        let incoming = Self {
            newlines: NewlineConverter::new(options.newlines_in),
            hex: options.hex_output.then(HexDump::new),
            timestamps: options.timestamps, line_start: true, after_cr: false,
            login,
        };
        (incoming, error)
    }

    pub fn start(&mut self) -> Vec<u8> {
        self.login.as_mut().map(ScriptRunner::start).unwrap_or_default()
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Received {
        self.feed_timed(bytes, || {
            let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            let sec = time.as_secs();
            [(sec / 3600 % 24) as u16, (sec / 60 % 60) as u16, (sec % 60) as u16, time.subsec_millis() as u16]
        })
    }

    pub fn feed_timed(&mut self, bytes: &[u8], clock: impl FnOnce() -> [u16; 4]) -> Received {
        let reply = self
            .login
            .as_mut()
            .map(|login| login.feed(bytes))
            .unwrap_or_default();
        if self.login.as_ref().is_some_and(ScriptRunner::done) {
            self.login = None;
        }
        let display = match self.hex.as_mut() {
            Some(hex) if self.newlines.keeps_input() => hex.format(bytes).into_bytes(),
            Some(hex) => hex.format(&self.newlines.convert(bytes)).into_bytes(),
            None => self.newlines.convert(bytes),
        };
        if !self.timestamps || display.is_empty() { return Received { display, reply }; }
        let stamp = std::cell::LazyCell::new(|| {
            let [h, m, s, ms] = clock();
            format!("\x1b[2m[{h:02}:{m:02}:{s:02}.{ms:03}] \x1b[22m")
        });
        let mut stamped = Vec::with_capacity(display.len());
        for byte in display {
            if self.line_start && !(self.after_cr && byte == b'\n') { stamped.extend_from_slice(stamp.as_bytes()); }
            stamped.push(byte);
            self.line_start = matches!(byte, b'\r' | b'\n');
            self.after_cr = byte == b'\r';
        }
        Received { display: stamped, reply }
    }
}

#[cfg(test)]
#[path = "../test/stream.rs"]
mod tests;
