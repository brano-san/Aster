use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Command {
    Window,
    Hidden,
    RecordVtFixture,
    InstallationQuit,
    DelegatedConsole { token: String },
    Open { dir: String },
    Run {
        command: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
    },
    Profile { name: String },
    Paste { text: String },
    PastePath { path: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub cwd: Option<String>,
    pub command: Command,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    Request(Command),
    ReplayFixture(String),
    Doctor,
    Version,
    Help,
    Error(String),
}

pub const USAGE: &str = "Usage:
  aster [--new-window]      open a new window
  aster [open] DIR          open a tab in DIR
  aster run [--] CMD ARGS   open a tab running CMD
  aster [--dir DIR] -e CMD [ARGS...]
  aster [--working-directory DIR] -- CMD [ARGS...]
  aster profile NAME        open a tab with the profile NAME
  aster paste TEXT          paste TEXT into the active tab
  aster paste-path PATH     paste a shell-quoted path into the active pane
  aster url URL             open an Aster profile or folder URL
  aster --hidden            start in the background when tray or dock is enabled
  aster --record-vt-fixtures
                            open a tab with terminal fixture recording enabled
  aster --replay-vt-fixture FILE
                            verify a terminal fixture without opening a window
  aster doctor              print a diagnostics report
  aster --safe-mode ...     start a separate instance without extensions
  aster --version | --help";

pub fn parse(args: &[String], cwd: Option<&Path>) -> Parsed {
    let absolute = |dir: &str| match cwd {
        Some(base) if Path::new(dir).is_relative() => base.join(dir).to_string_lossy().into_owned(),
        _ => dir.to_owned(),
    };
    let rest = |from: usize| args[from..].to_vec();
    if let Some(flag) = args.first() {
        let (option, value) = flag.split_once('=').map_or((flag.as_str(), None), |(name, value)| (name, Some(value)));
        if matches!(option, "--dir" | "--working-directory") {
            let (dir, tail) = match value {
                Some(dir) => (dir, &args[1..]),
                None if args.len() > 1 => (args[1].as_str(), &args[2..]),
                None => return Parsed::Error(format!("{option} needs a folder")),
            };
            if dir.is_empty() {
                return Parsed::Error(format!("{option} needs a folder"));
            }
            return match tail.first().map(String::as_str) {
                Some("-e" | "--" | "run") => parse_run(tail, Some(absolute(dir))),
                _ => Parsed::Error(format!("{option} needs -e, -- or run followed by a command")),
            };
        }
    }
    match args.first().map(String::as_str) {
        None => Parsed::Request(Command::Window),
        Some("--new-window") if args.len() == 1 => Parsed::Request(Command::Window),
        Some("--version" | "-V") => Parsed::Version,
        Some("doctor" | "--doctor") if args.len() == 1 => Parsed::Doctor,
        Some("--help" | "-h") => Parsed::Help,
        Some("--hidden") if args.len() == 1 => Parsed::Request(Command::Hidden),
        Some("--record-vt-fixtures") if args.len() == 1 => Parsed::Request(Command::RecordVtFixture),
        Some("--replay-vt-fixture") if args.len() == 2 && !args[1].is_empty() => Parsed::ReplayFixture(args[1].clone()),
        Some("--replay-vt-fixture") => Parsed::Error("--replay-vt-fixture takes one file".into()),
        #[cfg(windows)]
        Some(aster_platform_windows::defterm::CLIENT_ARG) if args.len() == 2 && aster_core::default_terminal::valid_token(&args[1]) => {
            Parsed::Request(Command::DelegatedConsole { token: args[1].clone() })
        }
        Some("open") => match args.len() {
            1 => Parsed::Request(Command::Open { dir: absolute(".") }),
            2 => Parsed::Request(Command::Open { dir: absolute(&args[1]) }),
            _ => Parsed::Error("open takes one folder".into()),
        },
        Some("run" | "-e" | "--") => parse_run(args, None),
        Some("profile") => match args.get(1..).unwrap_or_default() {
            [] => Parsed::Error("profile needs a name".into()),
            name => Parsed::Request(Command::Profile { name: name.join(" ") }),
        },
        Some("paste") => Parsed::Request(Command::Paste { text: rest(1).join(" ") }),
        Some("paste-path") if args.len() == 2 && !args[1].is_empty() && !args[1].chars().any(char::is_control) => {
            Parsed::Request(Command::PastePath { path: args[1].clone() })
        }
        Some("paste-path") => Parsed::Error("paste-path takes one path".into()),
        Some("url") => match args.get(1).filter(|_| args.len() == 2).and_then(|url| crate::url_scheme::parse(url)) {
            Some(crate::url_scheme::UrlCommand::Profile(name)) => Parsed::Request(Command::Profile { name }),
            Some(crate::url_scheme::UrlCommand::Open(dir)) => Parsed::Request(Command::Open { dir: absolute(&dir) }),
            None => Parsed::Error("invalid Aster URL".into()),
        },
        Some(flag) if flag.starts_with('-') => Parsed::Error(format!("unknown option {flag}")),
        Some(dir) if args.len() == 1 => Parsed::Request(Command::Open { dir: absolute(dir) }),
        Some(word) => Parsed::Error(format!("unknown command {word}")),
    }
}

fn parse_run(args: &[String], dir: Option<String>) -> Parsed {
    let start = if args[0] == "run" && args.get(1).is_some_and(|arg| arg == "--") { 2 } else { 1 };
    let command = &args[start..];
    if command.first().is_none_or(String::is_empty) {
        Parsed::Error(format!("{} needs a command", args[0]))
    } else {
        Parsed::Request(Command::Run { command: command.to_vec(), dir })
    }
}

impl Request {
    pub fn encode(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn decode(text: &str) -> Option<Request> {
        if cfg!(windows) && text == aster_platform::INSTALLATION_QUIT {
            return Some(Self { cwd: None, command: Command::InstallationQuit });
        }
        let request: Self = serde_json::from_str(text).ok()?;
        match &request.command {
            Command::DelegatedConsole { token } if !cfg!(windows) || !aster_core::default_terminal::valid_token(token) => None,
            _ => Some(request),
        }
    }
}

#[cfg(test)]
#[path = "../test/cli.rs"]
mod tests;
