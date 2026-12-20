use crate::input::{Key, Mods};
use crate::keys::Encoded;
use aster_vt::TermMode;
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum FunctionalKey {
    CapsLock = 57358, ScrollLock = 57359, NumLock = 57360, PrintScreen = 57361, Pause = 57362,
    Pad0 = 57399, Pad1 = 57400, Pad2 = 57401, Pad3 = 57402, Pad4 = 57403,
    Pad5 = 57404, Pad6 = 57405, Pad7 = 57406, Pad8 = 57407, Pad9 = 57408,
    PadDecimal = 57409, PadEnter = 57414, PadEqual = 57415, PadSeparator = 57416, PadLeft = 57417,
    PadRight = 57418, PadUp = 57419, PadDown = 57420, PadPageUp = 57421, PadPageDown = 57422,
    PadHome = 57423, PadEnd = 57424, PadInsert = 57425, PadDelete = 57426, PadBegin = 57427,
    MediaPlayPause = 57430, MediaStop = 57432, MediaNext = 57435, MediaPrevious = 57436, VolumeDown = 57438,
    VolumeUp = 57439, VolumeMute = 57440, RightShift = 57447, RightControl = 57448, RightAlt = 57449,
    RightMeta = 57450,
}

impl FunctionalKey {
    pub fn pad_digit(index: usize) -> Option<Self> {
        [Self::Pad0, Self::Pad1, Self::Pad2, Self::Pad3, Self::Pad4, Self::Pad5, Self::Pad6, Self::Pad7, Self::Pad8, Self::Pad9].get(index).copied()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyDetails {
    pub repeat: bool,
    pub altgr: bool,
    pub unmodified: Option<char>,
    pub shifted: Option<char>,
    pub base: Option<char>,
    pub functional: Option<u32>,
    pub locks: u8,
    pub text: String,
}

fn code(key: Key, details: &KeyDetails) -> Option<(u32, char)> {
    if let Some(functional) = details.functional { return Some((functional, 'u')); }
    let c = match key {
        Key::Char(c) => details.unmodified.unwrap_or(c.to_ascii_lowercase()),
        Key::Other => details.unmodified?,
        Key::Escape => '\x1b', Key::Enter => '\r', Key::Tab => '\t', Key::Backspace => '\x7f', Key::Space => ' ',
        Key::Up => return Some((1, 'A')), Key::Down => return Some((1, 'B')),
        Key::Left => return Some((1, 'D')), Key::Right => return Some((1, 'C')),
        Key::Home => return Some((1, 'H')), Key::End => return Some((1, 'F')),
        Key::Insert => return Some((2, '~')), Key::Delete => return Some((3, '~')),
        Key::PageUp => return Some((5, '~')), Key::PageDown => return Some((6, '~')),
        Key::F(n @ 1..=12) => return Some(([11,12,13,14,15,17,18,19,20,21,23,24][usize::from(n - 1)], '~')),
        Key::F(n @ 13..=35) => return Some((57363 + u32::from(n), 'u')),
        Key::Apps => return Some((57363, 'u')), Key::NumSlash => return Some((57410, 'u')),
        Key::NumStar => return Some((57411, 'u')), Key::NumMinus => return Some((57412, 'u')), Key::NumPlus => return Some((57413, 'u')),
        Key::Shift => return Some((57441, 'u')), Key::Control => return Some((57442, 'u')),
        Key::Alt => return Some((57443, 'u')), Key::Meta => return Some((57444, 'u')),
        _ => return None,
    };
    Some((c as u32, 'u'))
}

pub(crate) fn encode(key: Key, mods: Mods, mode: TermMode, details: &KeyDetails, release: bool) -> Option<Encoded> {
    if !mode.intersects(TermMode::KITTY_KEYBOARD_PROTOCOL) { return None; }
    let all = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
    let events = mode.contains(TermMode::REPORT_EVENT_TYPES);
    if release && !events || key.is_modifier() && !all { return None; }
    let (number, suffix) = code(key, details)?;
    let printable = details.functional.is_none() && matches!(key, Key::Char(_) | Key::Space | Key::Other);
    let modified = mods.alt || mods.ctrl || mods.meta;
    let disambiguate = mode.contains(TermMode::DISAMBIGUATE_ESC_CODES);
    let report_modified = modified && (disambiguate || events && details.repeat);
    if !release && !all && printable && !report_modified { return None; }
    if !all && details.functional.is_none() && matches!(key, Key::Enter | Key::Tab | Key::Backspace) && (!mods.any() || !disambiguate || release) { return None; }
    if !all && !disambiguate && !events { return None; }
    let mut buffer = format!("\x1b[{number}");
    if mode.contains(TermMode::REPORT_ALTERNATE_KEYS) && printable {
        let shifted = details.shifted.filter(|&c| mods.shift && c as u32 != number);
        let base = details.base.filter(|&c| c as u32 != number);
        if shifted.is_some() || base.is_some() {
            buffer.push(':');
            if let Some(c) = shifted { let _ = write!(buffer, "{}", c as u32); }
            if let Some(c) = base { let _ = write!(buffer, ":{}", c as u32); }
        }
    }
    let modifier = 1 + u16::from(mods.shift) + 2 * u16::from(mods.alt) + 4 * u16::from(mods.ctrl) + 8 * u16::from(mods.meta)
        + u16::from(if all || !printable { details.locks } else { 0 });
    let event = if release { 3 } else if details.repeat { 2 } else { 1 };
    let mut text = details.text.chars().filter(|c| !c.is_control()).peekable();
    let associated = all && mode.contains(TermMode::REPORT_ASSOCIATED_TEXT) && !release && text.peek().is_some();
    if modifier != 1 || events && event != 1 || associated {
        let _ = write!(buffer, ";{modifier}");
        if events && event != 1 { let _ = write!(buffer, ":{event}"); }
        if associated {
            for (i, c) in text.enumerate() { let _ = write!(buffer, "{}{}", if i == 0 { ';' } else { ':' }, c as u32); }
        }
    } else if number == 1 && suffix.is_ascii_uppercase() { buffer.truncate(2); }
    buffer.push(suffix);
    Some(Encoded { bytes: buffer.into_bytes(), swallows_char: !release && (printable || !details.text.is_empty() || matches!(key, Key::Enter | Key::Tab | Key::Backspace | Key::Escape)) })
}

#[cfg(test)]
#[path = "../test/keyboard_protocol.rs"]
mod tests;
