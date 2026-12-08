#[derive(Default)]
pub struct Sniffer {
    state: State,
    buf: Vec<u8>,
}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum State {
    #[default]
    Ground,
    Escape,
    Osc,
    OscEscape,
}

const MAX: usize = 4096;

impl Sniffer {
    pub(crate) fn in_osc(&self) -> bool { matches!(self.state, State::Osc | State::OscEscape) }

    pub fn feed(&mut self, bytes: &[u8], mut found: impl FnMut(usize, &[u8])) {
        let mut index = 0;
        while index < bytes.len() {
            if self.state == State::Ground {
                match bytes[index..].iter().position(|&b| b == 0x1b) {
                    Some(skip) => index += skip,
                    None => return,
                }
            }
            let b = bytes[index];
            self.state = match (self.state, b) {
                (State::Ground, 0x1b) => State::Escape,
                (State::Ground, _) => State::Ground,
                (State::Escape, b']') => {
                    self.buf.clear();
                    State::Osc
                }
                (State::Escape, 0x1b) => State::Escape,
                (State::Escape, _) => State::Ground,
                (State::Osc, 0x07) => {
                    found(index + 1, &self.buf);
                    State::Ground
                }
                (State::Osc, 0x1b) => State::OscEscape,
                (State::Osc, 0x18 | 0x1a) => State::Ground,
                (State::Osc, _) => {
                    if self.buf.len() < MAX {
                        self.buf.push(b);
                    }
                    State::Osc
                }
                (State::OscEscape, b'\\') => {
                    found(index + 1, &self.buf);
                    State::Ground
                }
                (State::OscEscape, b']') => {
                    self.buf.clear();
                    State::Osc
                }
                (State::OscEscape, _) => State::Ground,
            };
            index += 1;
        }
    }
}

pub(crate) enum CommandMark {
    Prompt,
    Input,
    Output(Option<(u64, String, crate::CommandTiming)>),
    Done(Option<i32>),
}

pub(crate) fn command_mark(payload: &[u8], saved: bool) -> Option<CommandMark> {
    let mut fields = payload.strip_prefix(b"133;")?.split(|&b| b == b';');
    match fields.next()? {
        b"A" => Some(CommandMark::Prompt),
        b"B" => Some(CommandMark::Input),
        b"C" => Some(CommandMark::Output(if saved { fields.next().and_then(|field| saved_command(field, fields.next())) } else { None })),
        b"D" => {
            let code = fields.next().and_then(|code| std::str::from_utf8(code).ok()?.parse().ok());
            Some(CommandMark::Done(code))
        }
        _ => None,
    }
}

fn saved_command(field: &[u8], meta: Option<&[u8]>) -> Option<(u64, String, crate::CommandTiming)> {
    let field = std::str::from_utf8(field).ok()?.strip_prefix("aster=")?;
    let (id, hex) = field.split_once(',')?;
    let id = id.parse::<u64>().ok().filter(|&id| id < u64::MAX)?;
    let command = decode_hex(hex)?;
    let timing = meta.and_then(|m| std::str::from_utf8(m).ok()?.strip_prefix("time=")).and_then(|s| {
        let mut parts = s.split(',');
        Some(crate::CommandTiming { started: parts.next()?.parse().ok()?, duration_ms: parts.next()?.parse().ok()?, cwd: parts.next().and_then(decode_hex) })
    }).unwrap_or_default();
    Some((id, command, timing))
}

fn decode_hex(hex: &str) -> Option<String> {
    if !hex.len().is_multiple_of(2) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let command: Vec<_> = (0..hex.len()).step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16)).collect::<Result<_, _>>().ok()?;
    String::from_utf8(command).ok()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn cwd(payload: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(payload).ok()?;
    let path = if let Some(uri) = text.strip_prefix("7;") {
        let rest = uri.strip_prefix("file://")?;
        let path = &rest[rest.find('/')?..];
        let path = percent_decode(path);
        let drive = path.as_bytes();
        if drive.len() >= 3 && drive[0] == b'/' && drive[2] == b':' && drive[1].is_ascii_alphabetic() {
            path[1..].replace('/', "\\")
        } else {
            path
        }
    } else if let Some(p) = text.strip_prefix("9;9;") {
        p.trim_matches('"').to_owned()
    } else {
        text.strip_prefix("1337;CurrentDir=")?.to_owned()
    };
    (!path.is_empty()).then_some(path)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressState {
    Normal,
    Error,
    Indeterminate,
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub state: ProgressState,
    pub percent: u8,
}

pub fn progress(payload: &[u8]) -> Option<Option<Progress>> {
    let text = std::str::from_utf8(payload).ok()?.strip_prefix("9;4")?;
    let mut parts = text.strip_prefix(';').unwrap_or(text).split(';');
    let state = parts.next().unwrap_or("0").trim();
    let percent = parts.next().and_then(|p| p.trim().parse::<u32>().ok()).unwrap_or(0).min(100) as u8;
    let state = match state {
        "" | "0" => return Some(None),
        "1" => ProgressState::Normal,
        "2" => ProgressState::Error,
        "3" => ProgressState::Indeterminate,
        "4" => ProgressState::Paused,
        _ => return None,
    };
    Some(Some(Progress { state, percent }))
}
