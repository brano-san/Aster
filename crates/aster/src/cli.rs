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
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pause: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
    },
    View { path: String },
    Profile { name: String },
    RecentProfile { number: usize },
    QuickConnect { provider: aster_core::quick_connect::Provider, query: String },
    Paste { text: String },
    PastePath { path: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub cwd: Option<String>,
    pub command: Command,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "query", rename_all = "kebab-case")]
pub enum Query {
    Forward { request: Request, print_id: bool, deadline: u64 },
    Control(crate::cli_control::Control),
    PaneList,
    PaneListJson,
    PaneText { window: Option<u64>, pane: u64, lines: Option<usize>, #[serde(default)] raw: bool },
    Recent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    PrintId(Command),
    Query(Query),
    Request(Command),
    ReplayFixture(String),
    Doctor,
    Version,
    Help,
    Error(String),
}

pub fn arguments(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Vec<String>, &'static str> {
    args.into_iter().skip(1).map(|arg| arg.into_string().map_err(|_| "Command-line arguments must be valid Unicode")).collect()
}

pub fn pending_launch(message: &str) -> bool {
    matches!(serde_json::from_str(message), Ok(Query::Forward { request, deadline, .. })
        if now_ms() < deadline && !matches!(request.command, Command::InstallationQuit | Command::DelegatedConsole { .. }))
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

pub const USAGE: &str = "Usage:
  aster [--new-window]      open a new window
  aster [open] DIR          open a tab in DIR
  aster run [--print-id] [--pause] [--] CMD ARGS   open a tab running CMD
  aster [--dir DIR] -e [--print-id] CMD [ARGS...]
  aster [--working-directory DIR] -- CMD [ARGS...]
  aster view FILE           open a read-only file viewer
  aster pane list [--json]  list panes in all windows
  aster pane text ID [--lines N] [--raw]    print pane text, --raw bypasses masking
  aster pane send ID [--enter] [--force] TEXT
  aster pane focus|close ID
  aster pane split ID [--right|--down] [--profile NAME] [-- CMD ARGS]
  aster tab rename ID TITLE
  aster tab color ID #rrggbb|none
  aster action ACTION-ID
  aster recent [N]          list recent profiles or open profile N
  aster quick-connect ssh|telnet|tcp|serial ADDRESS
                            connect using the selected protocol
  aster profile [--print-id] NAME   open a tab with the profile NAME
  --print-id               print WINDOW:PANE when a running instance replies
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
    if args.first().is_some_and(|s| s == "--print-id") {
        return match parse_command(&args[1..], cwd) {
            Parsed::Request(command @ (Command::Run { .. } | Command::Profile { .. })) => Parsed::PrintId(command),
            _ => Parsed::Error("--print-id requires a command or profile".into()),
        };
    }
    parse_command(args, cwd)
}

fn parse_command(args: &[String], cwd: Option<&Path>) -> Parsed {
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
        Some("pane") => match &args[1..] {
            [list] if list == "list" => Parsed::Query(Query::PaneList),
            [list, flag] if list == "list" && flag == "--json" => Parsed::Query(Query::PaneListJson),
            [op, id, rest @ ..] if op == "text" => {
                let (window, pane) = match id.split_once(':') {
                    Some((w, p)) => match w.parse() { Ok(w) => (Some(w), p), Err(_) => return Parsed::Error("invalid window id".into()) },
                    None => (None, id.as_str()),
                };
                let Ok(pane) = pane.parse() else { return Parsed::Error("invalid pane id".into()) };
                let (mut lines, mut raw) = (None, false);
                let mut options = rest.iter();
                while let Some(flag) = options.next() {
                    match flag.as_str() {
                        "--raw" if !raw => raw = true,
                        "--lines" if lines.is_none() => {
                            let Some(n) = options.next().and_then(|n| n.parse().ok()) else { return Parsed::Error("invalid line count".into()) };
                            lines = Some(n);
                        }
                        _ => return Parsed::Error("expected --lines N or --raw".into()),
                    }
                }
                Parsed::Query(Query::PaneText { window, pane, lines, raw })
            }
            _ => crate::cli_control::parse("pane", &args[1..]),
        },
        Some(group @ ("tab" | "action")) => crate::cli_control::parse(group, &args[1..]),
        Some("recent") => match &args[1..] {
            [] => Parsed::Query(Query::Recent),
            [n] => match n.parse::<usize>() {
                Ok(number) if number > 0 => Parsed::Request(Command::RecentProfile { number }),
                _ => Parsed::Error("recent takes a positive profile number".into()),
            },
            _ => Parsed::Error("recent takes a positive profile number".into()),
        },
        Some("quick-connect") => {
            use aster_core::quick_connect::Provider;
            let [kind, query] = &args[1..] else { return Parsed::Error("quick-connect requires a protocol and an address".into()) };
            let provider = match kind.as_str() {
                "ssh" => Provider::Ssh, "telnet" => Provider::Telnet, "tcp" => Provider::Tcp, "serial" => Provider::Serial,
                _ => return Parsed::Error("unknown quick-connect protocol".into()),
            };
            if query.trim().is_empty() || query.chars().any(char::is_control) { return Parsed::Error("invalid connection address".into()); }
            Parsed::Request(Command::QuickConnect { provider, query: query.clone() })
        }
        Some("open") => match args.len() {
            1 => Parsed::Request(Command::Open { dir: absolute(".") }),
            2 => Parsed::Request(Command::Open { dir: containing_folder(absolute(&args[1])) }),
            _ => Parsed::Error("open takes one folder".into()),
        },
        Some("run" | "-e" | "--") => parse_run(args, None),
        Some("view") => match &args[1..] {
            [file] => Parsed::Request(Command::View { path: absolute(file) }),
            _ => Parsed::Error("view requires one file".into()),
        },
        Some("profile") => {
            let print = args.get(1).is_some_and(|s| s == "--print-id");
            let name = args[1 + usize::from(print)..].join(" ");
            if name.trim().is_empty() { return Parsed::Error("profile needs a name".into()); }
            let command = Command::Profile { name };
            if print { Parsed::PrintId(command) } else { Parsed::Request(command) }
        },
        Some("paste") => Parsed::Request(Command::Paste { text: rest(1).join(" ") }),
        Some("paste-path") if args.len() == 2 && !args[1].is_empty() && !args[1].chars().any(char::is_control) => {
            Parsed::Request(Command::PastePath { path: args[1].clone() })
        }
        Some("paste-path") => Parsed::Error("paste-path takes one path".into()),
        Some(word) if word == "url" || word.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("aster://")) => match args {
            [_, url] if word == "url" => parse_url(url, absolute),
            [url] if word != "url" => parse_url(url, absolute),
            _ => Parsed::Error("invalid Aster URL".into()),
        },
        Some(flag) if flag.starts_with('-') => Parsed::Error(format!("unknown option {flag}")),
        Some(dir) if args.len() == 1 => Parsed::Request(Command::Open { dir: containing_folder(absolute(dir)) }),
        Some(word) => Parsed::Error(format!("unknown command {word}")),
    }
}

fn containing_folder(path: String) -> String {
    let target = Path::new(&path);
    match target.parent().filter(|_| target.is_file()) {
        Some(folder) => folder.to_string_lossy().into_owned(),
        None => path,
    }
}

fn parse_url(url: &str, absolute: impl FnOnce(&str) -> String) -> Parsed {
    match crate::url_scheme::parse(url) {
        Some(crate::url_scheme::UrlCommand::Profile(name)) => Parsed::Request(Command::Profile { name }),
        Some(crate::url_scheme::UrlCommand::Open(dir)) => Parsed::Request(Command::Open { dir: absolute(&dir) }),
        None => Parsed::Error("invalid Aster URL".into()),
    }
}

fn parse_run(args: &[String], dir: Option<String>) -> Parsed {
    let (mut pause, mut print, mut start) = (false, false, 1);
    while let Some(flag) = args.get(start) {
        match flag.as_str() {
            "--pause" if args[0] == "run" && !pause => pause = true,
            "--print-id" if args[0] != "--" && !print => print = true,
            _ => break,
        }
        start += 1;
    }
    if args[0] == "run" && args.get(start).is_some_and(|arg| arg == "--") { start += 1; }
    let command = &args[start..];
    if command.first().is_none_or(String::is_empty) {
        Parsed::Error(format!("{} needs a command", args[0]))
    } else {
        let command = Command::Run { command: command.to_vec(), dir, pause };
        if print { Parsed::PrintId(command) } else { Parsed::Request(command) }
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
