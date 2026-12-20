use aster_core::keyboard_protocol::{FunctionalKey, KeyDetails};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

fn first(units: &[u16]) -> Option<char> {
    char::decode_utf16(units.iter().copied()).next().map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
}

fn translated<T>(vk: u16, scan: u32, state: &[u8; 256], layout: HKL, decode: impl FnOnce(&[u16]) -> T) -> T {
    let mut buffer = [0; 16];
    let n = unsafe { ToUnicodeEx(u32::from(vk), scan, state, &mut buffer, 4, Some(layout)) };
    decode(&buffer[..n.max(0) as usize])
}

fn us_position(scan: u32) -> Option<char> {
    Some(match scan {
        2..=11 => b"1234567890"[(scan - 2) as usize] as char,
        12 => '-', 13 => '=', 16..=25 => b"qwertyuiop"[(scan - 16) as usize] as char,
        26 => '[', 27 => ']', 30..=38 => b"asdfghjkl"[(scan - 30) as usize] as char,
        39 => ';', 40 => '\'', 41 => '`', 43 => '\\',
        44..=50 => b"zxcvbnm"[(scan - 44) as usize] as char, 51 => ',', 52 => '.', 53 => '/',
        _ => return None,
    })
}

fn functional(vk: VIRTUAL_KEY, scan: u32, extended: bool) -> Option<FunctionalKey> {
    Some(match vk {
        VK_CAPITAL => FunctionalKey::CapsLock, VK_SCROLL => FunctionalKey::ScrollLock, VK_NUMLOCK => FunctionalKey::NumLock, VK_SNAPSHOT => FunctionalKey::PrintScreen, VK_PAUSE => FunctionalKey::Pause,
        VK_DECIMAL => FunctionalKey::PadDecimal, VK_RETURN if extended => FunctionalKey::PadEnter, VK_SEPARATOR => FunctionalKey::PadSeparator,
        VK_LEFT if !extended => FunctionalKey::PadLeft, VK_RIGHT if !extended => FunctionalKey::PadRight, VK_UP if !extended => FunctionalKey::PadUp, VK_DOWN if !extended => FunctionalKey::PadDown,
        VK_PRIOR if !extended => FunctionalKey::PadPageUp, VK_NEXT if !extended => FunctionalKey::PadPageDown, VK_HOME if !extended => FunctionalKey::PadHome, VK_END if !extended => FunctionalKey::PadEnd,
        VK_INSERT if !extended => FunctionalKey::PadInsert, VK_DELETE if !extended => FunctionalKey::PadDelete, VK_CLEAR => FunctionalKey::PadBegin,
        VK_MEDIA_PLAY_PAUSE => FunctionalKey::MediaPlayPause, VK_MEDIA_NEXT_TRACK => FunctionalKey::MediaNext, VK_MEDIA_PREV_TRACK => FunctionalKey::MediaPrevious, VK_MEDIA_STOP => FunctionalKey::MediaStop,
        VK_VOLUME_DOWN => FunctionalKey::VolumeDown, VK_VOLUME_UP => FunctionalKey::VolumeUp, VK_VOLUME_MUTE => FunctionalKey::VolumeMute,
        VK_SHIFT if scan == 0x36 => FunctionalKey::RightShift, VK_CONTROL if extended => FunctionalKey::RightControl, VK_MENU if extended => FunctionalKey::RightAlt, VK_RWIN => FunctionalKey::RightMeta,
        _ if (VK_NUMPAD0.0..=VK_NUMPAD9.0).contains(&vk.0) => FunctionalKey::pad_digit(usize::from(vk.0 - VK_NUMPAD0.0))?,
        _ => return None,
    })
}

pub fn details(vk: u16, flags: isize, pressed: bool) -> KeyDetails {
    let scan = ((flags >> 16) & 255) as u32;
    let extended = flags & (1 << 24) != 0;
    let mut state = [0; 256];
    let layout = unsafe { GetKeyboardLayout(0) };
    let _ = unsafe { GetKeyboardState(&mut state) };
    let locks = (state[VK_CAPITAL.0 as usize] & 1) * 64 + (state[VK_NUMLOCK.0 as usize] & 1) * 128;
    let mut clean = [0; 256];
    let text = if pressed { translated(vk, scan, &state, layout, String::from_utf16_lossy) } else { String::new() };
    let altgr = pressed && state[VK_RMENU.0 as usize] & 128 != 0 && state[VK_CONTROL.0 as usize] & 128 != 0
        && !text.is_empty() && text.chars().all(|c| !c.is_control()) && {
            let mut plain = state;
            for modifier in [VK_CONTROL, VK_LCONTROL, VK_RCONTROL, VK_MENU, VK_LMENU, VK_RMENU] { plain[modifier.0 as usize] = 0; }
            text != translated(vk, scan, &plain, layout, String::from_utf16_lossy)
        };
    let unmodified = translated(vk, scan, &clean, layout, first).filter(|c| !c.is_control());
    clean[VK_SHIFT.0 as usize] = 128;
    let shifted = if state[VK_SHIFT.0 as usize] & 128 != 0 { translated(vk, scan, &clean, layout, first) } else { None };
    KeyDetails { altgr, repeat: pressed && flags & (1 << 30) != 0, unmodified, shifted, base: us_position(scan),
        functional: functional(VIRTUAL_KEY(vk), scan, extended).map(|key| key as u32), locks, text }
}

#[cfg(test)]
#[path = "../test/keyboard.rs"]
mod tests;
