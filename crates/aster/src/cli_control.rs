use crate::cli::{Command, Parsed, Query};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target { pub window: Option<u64>, pub id: u64 }

impl Target {
    fn parse(text: &str) -> Option<Self> {
        let (window, id) = match text.split_once(':') {
            Some((window, id)) => (Some(window.parse().ok()?), id),
            None => (None, text),
        };
        Some(Self { window, id: id.parse().ok()? })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Control {
    Send { target: Target, text: String, enter: bool, force: bool },
    Focus { target: Target },
    Close { target: Target },
    Split { target: Target, down: bool, profile: Option<String>, command: Vec<String> },
    Rename { target: Target, title: String },
    Color { target: Target, color: Option<String> },
    Action { id: String },
    Launch { command: Command, cwd: Option<String> },
}

impl Control {
    pub fn target(&self) -> Option<(&Target, bool)> {
        match self {
            Self::Send { target, .. } | Self::Split { target, .. } | Self::Close { target } | Self::Focus { target } => Some((target, false)),
            Self::Rename { target, .. } | Self::Color { target, .. } => Some((target, true)),
            _ => None,
        }
    }
}

pub fn parse(group: &str, args: &[String]) -> Parsed {
    let bad = |error: &str| Parsed::Error(error.into());
    let control = if group == "action" {
        let [id] = args else { return bad("expected one action id") };
        if aster_core::keymap::Action::named(id).is_none() { return bad("unknown action id"); }
        Control::Action { id: id.clone() }
    } else {
        let [op, id, rest @ ..] = args else { return bad("expected an operation and an id") };
        let Some(target) = Target::parse(id) else { return bad("invalid target id") };
        match (group, op.as_str()) {
            ("pane", "focus") if rest.is_empty() => Control::Focus { target },
            ("pane", "close") if rest.is_empty() => Control::Close { target },
            ("pane", "send") => {
                let (mut enter, mut force, mut literal) = (false, false, false);
                let mut words = Vec::new();
                for arg in rest {
                    match arg.as_str() {
                        "--" if !literal => literal = true,
                        "--enter" if !literal => enter = true,
                        "--force" if !literal => force = true,
                        _ => words.push(arg.as_str()),
                    }
                }
                if words.is_empty() && !enter { return bad("expected text or --enter"); }
                Control::Send { target, text: words.join(" "), enter, force }
            }
            ("pane", "split") => {
                let mut direction = None;
                let mut profile = None;
                let mut command = Vec::new();
                let mut args = rest.iter();
                while let Some(arg) = args.next() {
                    match arg.as_str() {
                        "--right" | "--down" if direction.is_none() => direction = Some(arg == "--down"),
                        "--profile" if profile.is_none() => {
                            let Some(name) = args.next().filter(|s| !s.is_empty()) else { return bad("expected profile name") };
                            profile = Some(name.clone());
                        }
                        "--" => {
                            command.extend(args.cloned());
                            if command.first().is_none_or(String::is_empty) { return bad("expected command after --"); }
                            break;
                        }
                        _ => return bad("invalid split option"),
                    }
                }
                Control::Split { target, down: direction.unwrap_or(false), profile, command }
            }
            ("tab", "rename") if !rest.is_empty() && !rest.iter().any(|s| s.chars().any(char::is_control)) =>
                Control::Rename { target, title: rest.join(" ") },
            ("tab", "color") if rest.len() == 1 => {
                let color = &rest[0];
                if color != "none" && !valid_color(color) { return bad("expected #rrggbb or none"); }
                Control::Color { target, color: (color != "none").then(|| color.clone()) }
            }
            _ => return bad("invalid control command"),
        }
    };
    Parsed::Query(Query::Control(control))
}

pub fn valid_color(color: &str) -> bool {
    color.strip_prefix('#').is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
