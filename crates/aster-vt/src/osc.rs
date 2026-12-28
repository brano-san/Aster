#[derive(Default)]
pub struct Sniffer {
    state: State,
    buf: Vec<u8>,
    limit: usize,
}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum State {
    #[default]
    Ground,
    Escape,
    Osc,
    OscEscape,
    SchemeQuery(usize),
    Repeat { count: u16, counting: bool },
    Align,
    Mode { number: u16, clears: bool },
    Version(bool),
    Dcs,
    DcsEscape,
}

pub(crate) enum Sequence<'a> { Osc(&'a [u8]), Repeat(usize), Rows(usize), Reset, Modes, SchemeQuery, Version, Capabilities(&'a [u8]) }

const MAX: usize = 4096;
pub(crate) const WORK_BATCH: usize = 64 * 1024;
const CELLS_PER_REPEAT: usize = 64;

fn rows_touched(last: u8, count: u16) -> usize {
    match last {
        b'J' => usize::MAX,
        b'S' | b'T' | b'L' | b'M' => count.max(1).into(),
        _ => 1,
    }
}

pub(crate) fn text_work(bytes: &[u8], size: crate::Size, inserting: bool) -> usize {
    bytes.iter().filter(|b| inserting || matches!(b, b'\t'..=0x0c)).count() * Sequence::Rows(1).work(size, false)
}

impl Sequence<'_> {
    pub(crate) fn work(&self, size: crate::Size, clusters: bool) -> usize {
        match *self {
            Self::Repeat(count) if clusters => count,
            Self::Repeat(count) => count.min(crate::command_handler::repeat_limit(size.cols, size.rows)),
            Self::Rows(rows) => (rows.min(size.rows) * size.cols).div_ceil(CELLS_PER_REPEAT),
            Self::Reset => Self::Rows(usize::MAX).work(size, clusters),
            _ => 0,
        }
    }

    pub(crate) fn held_work(&self, size: crate::Size, clusters: bool) -> usize {
        if matches!(self, Self::Modes | Self::Reset) { WORK_BATCH } else { self.work(size, clusters) }
    }
}

#[derive(Default)]
pub(crate) struct Envelope {
    escape: bool,
    pending: Vec<u8>,
    discarded: bool,
    private: bool,
}

fn guard_color_lengths(payload: &mut [u8]) {
    let mut fields = payload.split_mut(|&b| b == b';');
    let Some(command) = fields.next() else { return };
    let code = command.iter().filter(|&&b| b >= b' ');
    let indexed = code.clone().eq(b"4");
    if !indexed && !code.clone().eq(b"10") && !code.clone().eq(b"11") && !code.eq(b"12") { return; }
    for (index, field) in fields.enumerate() {
        if field.len() <= 13 || indexed && index % 2 == 0 { continue; }
        let mut bytes = field.iter().filter(|&&b| b >= b' ');
        if bytes.next() == Some(&b'#') && bytes.nth(12).is_some() { field.fill(b' '); }
    }
}

impl Envelope {
    pub(crate) fn escape_pending(&self) -> bool { self.escape }

    pub(crate) fn active(&self) -> bool { self.discarded || !self.pending.is_empty() }

    pub(crate) fn feed(&mut self, bytes: &[u8], private: bool, mut emit: impl FnMut(&[u8], bool)) {
        let mut start = 0;
        let mut at = 0;
        while at < bytes.len() {
            if !self.escape && !self.active() {
                let Some(next) = bytes[at..].iter().position(|&b| b == 27) else { break };
                at += next + 1;
                self.escape = true;
                continue;
            }
            let b = bytes[at];
            if self.escape {
                if b == b']' {
                    if start < at { emit(&bytes[start..at], private); }
                    self.pending.push(b);
                    self.private = private;
                    self.escape = false;
                } else if matches!(b, 24 | 26 | 32..=126) {
                    self.escape = false;
                }
            } else if matches!(b, 7 | 24 | 26 | 27) {
                if self.discarded || matches!(b, 24 | 26) {
                    emit(if b == 27 { b"\x18\x1b" } else { b"\x18" }, private);
                } else {
                    guard_color_lengths(&mut self.pending[1..]);
                    self.pending.push(b);
                    emit(&self.pending, self.private || private);
                }
                self.pending.clear();
                if self.pending.capacity() > 32768 { self.pending = Vec::new(); }
                self.discarded = false;
                self.escape = b == 27;
                start = at + 1;
            } else if !self.discarded {
                let limit = if self.pending.starts_with(b"]52;") { 1_398_112 } else { 20 * 1024 };
                if self.pending.len() >= limit {
                    self.discarded = true;
                    self.pending = Vec::new();
                } else {
                    self.pending.push(b);
                    self.private |= private;
                }
            }
            at += 1;
        }
        if !self.active() && start < bytes.len() { emit(&bytes[start..], private); }
    }
}

pub(crate) fn repeat_batch(bytes: &[u8], size: crate::Size, clusters: bool) -> usize {
    let mut budget = WORK_BATCH;
    let mut length = bytes.len();
    Sniffer::default().scan(bytes, |end, sequence| {
        if budget == 0 { return; }
        budget = budget.saturating_sub(sequence.work(size, clusters));
        if budget == 0 { length = end; }
    });
    length
}

impl Sniffer {
    pub(crate) fn in_osc(&self) -> bool { matches!(self.state, State::Osc | State::OscEscape) }

    pub fn feed(&mut self, bytes: &[u8], mut found: impl FnMut(usize, &[u8])) {
        self.scan(bytes, |end, item| if let Sequence::Osc(data) = item { found(end, data); });
    }

    pub(crate) fn scan(&mut self, bytes: &[u8], mut found: impl FnMut(usize, Sequence<'_>)) {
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
                    self.limit = MAX;
                    State::Osc
                }
                (State::Escape | State::Align | State::Mode { .. }, 0x1b) => State::Escape,
                (State::Escape | State::OscEscape | State::DcsEscape, b'c') => { found(index + 1, Sequence::Reset); State::Ground }
                (State::Align, b'8') => { found(index + 1, Sequence::Rows(usize::MAX)); State::Ground }
                (State::Escape | State::OscEscape | State::DcsEscape, b'D' | b'E' | b'M') => { found(index + 1, Sequence::Rows(1)); State::Ground }
                (State::SchemeQuery(0) | State::Repeat { .. }, b'J' | b'S' | b'T' | b'L' | b'M' | b'K' | b'X' | b'@' | b'P') => {
                    let count = if let State::Repeat { count, .. } = self.state { count } else { 0 };
                    found(index + 1, Sequence::Rows(rows_touched(b, count)));
                    State::Ground
                }
                (State::SchemeQuery(0) | State::Repeat { .. }, b'h') => { found(index + 1, Sequence::Modes); State::Ground }
                (State::SchemeQuery(0), b':' | b';') => State::Repeat { count: 0, counting: false },
                (State::Escape | State::OscEscape | State::DcsEscape, b'#') => State::Align,
                (State::Escape, b'[') => State::SchemeQuery(0),
                (State::SchemeQuery(_), 0x1b) => State::Escape,
                (State::SchemeQuery(0), b'0'..=b'9') => State::Repeat { count: u16::from(b - b'0'), counting: true },
                (State::Repeat { count, counting: true }, b'0'..=b'9') => {
                    State::Repeat { count: count.saturating_mul(10).saturating_add(u16::from(b - b'0')), counting: true }
                }
                (State::Repeat { count, .. }, b'0'..=b';') => State::Repeat { count, counting: false },
                (State::Repeat { count, .. }, b'b') => { found(index + 1, Sequence::Repeat(count.into())); State::Ground }
                (State::Repeat { .. }, 0x1b) => State::Escape,
                (State::Escape | State::Align | State::Mode { .. } | State::SchemeQuery(_) | State::Repeat { .. }, 0..=0x17 | 0x19 | 0x1c..=0x1f | 0x7f..) => self.state,
                (State::Repeat { .. } | State::Align, _) => State::Ground,
                (State::SchemeQuery(1), b'0'..=b'8') => State::Mode { number: u16::from(b - b'0'), clears: false },
                (State::SchemeQuery(1..), b';') => State::Mode { number: 0, clears: false },
                (State::Mode { number, clears }, b'0'..=b'9') => State::Mode { number: number.saturating_mul(10).saturating_add(u16::from(b - b'0')), clears },
                (State::Mode { number, clears }, b';' | b':' | b'h' | b'l') => {
                    let clears = clears || matches!(number, 3 | 47 | 1047 | 1049);
                    if matches!(b, b';' | b':') { State::Mode { number: 0, clears } } else {
                        if clears { found(index + 1, if b == b'l' { Sequence::Reset } else { Sequence::Rows(usize::MAX) }); }
                        State::Ground
                    }
                }
                (State::Mode { .. }, _) => State::Ground,
                (State::SchemeQuery(0), b'>') => State::Version(false),
                (State::Version(false), b'0') => State::Version(true),
                (State::Version(_), b'q') => { found(index + 1, Sequence::Version); State::Ground }
                (State::Version(_), 0x1b) => State::Escape,
                (State::Version(_), _) => State::Ground,
                (State::Escape, b'P') => { self.buf.clear(); State::Dcs }
                (State::Dcs, 0x1b) => State::DcsEscape,
                (State::Dcs, 0x18 | 0x1a) => State::Ground,
                (State::Dcs, _) => {
                    if self.buf.len() <= MAX { self.buf.push(b); }
                    State::Dcs
                }
                (State::DcsEscape, b'\\') => {
                    if let Some(names) = self.buf.strip_prefix(b"+q").filter(|_| self.buf.len() <= MAX) {
                        found(index + 1, Sequence::Capabilities(names));
                    }
                    State::Ground
                }
                (State::OscEscape | State::DcsEscape, b'[') => State::SchemeQuery(0),
                (State::OscEscape | State::DcsEscape, 0x1b) => State::Escape,
                (State::DcsEscape, _) => State::Ground,
                (State::SchemeQuery(n), b) if b == b"?996n"[n] => {
                    if n == 4 { found(index + 1, Sequence::SchemeQuery); State::Ground } else { State::SchemeQuery(n + 1) }
                }
                (State::SchemeQuery(2..), b'0'..=b'9') => State::Mode { number: 9, clears: false },
                (State::SchemeQuery(_), _) => State::Ground,
                (State::Escape, _) => State::Ground,
                (State::Osc, 0x07) => {
                    found(index + 1, Sequence::Osc(&self.buf));
                    State::Ground
                }
                (State::Osc, 0x1b) => State::OscEscape,
                (State::Osc, 0x18 | 0x1a) => State::Ground,
                (State::Osc, _) => {
                    if self.buf.len() < self.limit {
                        self.buf.push(b);
                        if self.buf.len() == MAX && self.buf.starts_with(b"1337;SetUserVar=") {
                            self.limit = USER_VAR_LIMIT + 1;
                        }
                        if self.buf.len() == MAX && (self.buf.starts_with(b"9;") || self.buf.starts_with(b"777;notify;") || self.buf.starts_with(b"99;")) {
                            let header = self.buf.iter().enumerate().filter(|(_, byte)| **byte == b';').nth(1).map_or(0, |(i, _)| i + 1);
                            self.limit = 16384 + header;
                        }
                    }
                    State::Osc
                }
                (State::OscEscape, b'\\') => {
                    found(index + 1, Sequence::Osc(&self.buf));
                    State::Ground
                }
                (State::OscEscape, b']') => {
                    self.buf.clear();
                    self.limit = MAX;
                    State::Osc
                }
                (State::OscEscape, _) => State::Ground,
            };
            index += 1;
        }
    }
}

pub(crate) enum CommandMark {
    Prompt { redraw: bool },
    Input,
    Output(Option<(u64, String, crate::CommandTiming)>),
    Done(Option<i32>),
}

pub(crate) fn command_mark(payload: &[u8], saved: bool) -> Option<CommandMark> {
    let mut fields = payload.strip_prefix(b"133;")?.split(|&b| b == b';');
    match fields.next()? {
        b"A" => Some(CommandMark::Prompt { redraw: !saved && fields.any(|f| f == b"redraw=1") }),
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

pub(crate) fn decode_hex(hex: &str) -> Option<String> {
    if !hex.len().is_multiple_of(2) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let command: Vec<_> = (0..hex.len()).step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16)).collect::<Result<_, _>>().ok()?;
    String::from_utf8(command).ok()
}

fn percent_decode(s: &str) -> std::borrow::Cow<'_,str> {
    let bytes = s.as_bytes();
    if !bytes.contains(&b'%') { return s.into(); }
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() && bytes[i+1..i+3].iter().all(u8::is_ascii_hexdigit) {
            if let Some(v) = std::str::from_utf8(&bytes[i+1..i+3]).ok().and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()).into()
}

const USER_VAR_LIMIT: usize = b"1337;SetUserVar=".len() + 128 + 1 + 5464;

pub(crate) fn user_var(payload: &[u8]) -> Option<(&str, String)> {
    let args = payload.strip_prefix(b"1337;SetUserVar=")?;
    if payload.len() > USER_VAR_LIMIT { return None; }
    let split = args.iter().position(|&b| b == b'=')?;
    let name = std::str::from_utf8(&args[..split]).ok()?;
    let encoded = &args[split+1..];
    if name.is_empty() || name.len() > 128 || name.contains(char::is_control) || encoded.len() > 5464 { return None; }
    let bytes = crate::graphics::base64(encoded, &std::sync::atomic::AtomicBool::new(false))?;
    if bytes.len() > 4096 { return None; }
    Some((name, String::from_utf8(bytes).ok()?))
}

pub fn cwd(payload: &[u8]) -> Option<std::borrow::Cow<'_,str>> {
    let text = std::str::from_utf8(payload).ok()?;
    let path = if let Some(uri) = text.strip_prefix("7;") {
        let rest = uri.strip_prefix("file://")?;
        let path = &rest[rest.find('/')?..];
        let path = percent_decode(path);
        let drive = path.as_bytes();
        if drive.len() >= 3 && drive[0] == b'/' && drive[2] == b':' && drive[1].is_ascii_alphabetic() {
            path[1..].replace('/', "\\").into()
        } else {
            path
        }
    } else if let Some(p) = text.strip_prefix("9;9;") {
        p.trim_matches('"').into()
    } else {
        text.strip_prefix("1337;CurrentDir=")?.into()
    };
    (!path.is_empty()).then_some(path)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgramState { Working, Waiting, Done, Error }

pub(crate) fn program_status(payload: &[u8]) -> Option<(Option<ProgramState>, &[u8])> {
    let mut fields = payload.strip_prefix(b"777;aster-status;")?.splitn(2, |&b| b == b';');
    let state = match fields.next()? {
        b"working" => Some(ProgramState::Working), b"waiting" => Some(ProgramState::Waiting),
        b"done" => Some(ProgramState::Done), b"error" => Some(ProgramState::Error), b"idle" => None,
        _ => return None,
    };
    Some((state, fields.next().unwrap_or_default()))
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
