use crate::input::{Key, MouseButton, WheelDirection};

pub(crate) const NAMED: &[(Key, &str)] = &[
    (Key::Up, "Up"),
    (Key::Down, "Down"),
    (Key::Left, "Left"),
    (Key::Right, "Right"),
    (Key::PageUp, "PageUp"),
    (Key::PageDown, "PageDown"),
    (Key::Home, "Home"),
    (Key::End, "End"),
    (Key::Enter, "Enter"),
    (Key::Escape, "Escape"),
    (Key::Backspace, "Backspace"),
    (Key::Delete, "Delete"),
    (Key::Insert, "Insert"),
    (Key::Tab, "Tab"),
    (Key::Space, "Space"),
    (Key::Apps, "Apps"),
    (Key::NumPlus, "NumPlus"),
    (Key::NumMinus, "NumMinus"),
    (Key::NumStar, "NumStar"),
    (Key::NumSlash, "NumSlash"),
    (Key::Mouse(MouseButton::Left), "MouseLeft"),
    (Key::Mouse(MouseButton::Right), "MouseRight"),
    (Key::Mouse(MouseButton::Middle), "MouseMiddle"),
    (Key::Mouse(MouseButton::Back), "MouseBack"),
    (Key::Mouse(MouseButton::Forward), "MouseForward"),
    (Key::Wheel(WheelDirection::Up), "WheelUp"),
    (Key::Wheel(WheelDirection::Down), "WheelDown"),
    (Key::Wheel(WheelDirection::Left), "WheelLeft"),
    (Key::Wheel(WheelDirection::Right), "WheelRight"),
];

pub(crate) fn parse(name: &str) -> Option<Key> {
    NAMED.iter().find(|(_, label)| name.eq_ignore_ascii_case(label)).map(|&(key, _)| key)
}

pub(crate) fn label(key: Key) -> Option<&'static str> {
    NAMED.iter().find(|&&(k, _)| k == key).map(|&(_, name)| name)
}
