use crate::config::Config;
use crate::i18n::t;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub use aster_proto::ssh::{SshOptions, SshProxy};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OnExit {
    #[serde(skip)]
    #[default]
    Inherit,
    Auto,
    Keep,
    Close,
    Reconnect,
}

impl OnExit {
    fn is_inherited(&self) -> bool {
        *self == Self::Inherit
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct ProfileDefaults {
    #[serde(skip_serializing_if = "crate::logging::Overrides::empty")]
    pub logging: crate::logging::Overrides,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    pub cwd: Option<String>,
    pub scheme: Option<String>,
    pub color: Option<String>,
    pub keep_tab_title: Option<bool>,
    pub clear_after_connect: Option<bool>,
    pub clipboard_write: Option<crate::config::ClipboardWrite>,
    pub stream: Option<Stream>,
    pub on_exit: Option<OnExit>,
    pub ssh_options: Option<SshOptions>,
    pub admin: Option<bool>,
    #[serde(rename = "shell-integration", skip_serializing_if = "Option::is_none")]
    pub shell_integration: Option<bool>,
    pub ssh: Option<String>,
    pub socket: Option<String>,
    pub serial: Option<aster_proto::serial::Defaults>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct ProfileGroup {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub defaults: BTreeMap<String, ProfileDefaults>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileKind {
    Layout,
    Ssh,
    Serial,
    Socket,
    Local,
}

impl ProfileKind {
    pub(crate) const WITH_DEFAULTS: [Self; 4] = [Self::Local, Self::Ssh, Self::Serial, Self::Socket];

    pub fn key(self) -> &'static str {
        match self {
            Self::Layout => "layout",
            Self::Ssh => "ssh",
            Self::Serial => "serial",
            Self::Socket => "socket",
            Self::Local => "local",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Layout => t("Layout"),
            Self::Ssh => t("SSH"),
            Self::Serial => t("Serial"),
            Self::Socket => t("Network"),
            Self::Local => t("Local"),
        }
    }

    pub(crate) fn is_connection(self) -> bool { matches!(self, Self::Ssh | Self::Serial | Self::Socket) }

    pub(crate) fn defaults(self, values: &BTreeMap<String, ProfileDefaults>) -> Option<&ProfileDefaults> {
        if self == Self::Layout { None } else { values.get(self.key()) }
    }
}

pub(crate) fn group_chain<'a>(name: &str, config: &'a Config) -> Vec<&'a ProfileGroup> {
    let groups = &config.groups;
    let mut group = groups.iter().find(|g| g.name == name);
    let mut chain: Vec<&ProfileGroup> = Vec::new();
    while let Some(current) = group {
        if chain.iter().any(|&seen| std::ptr::eq(seen, current)) {
            break;
        }
        chain.push(current);
        group = current.parent.as_deref().filter(|p| !p.is_empty()).and_then(|p| {
            groups.iter().find(|g| g.id == p).or_else(|| groups.iter().find(|g| g.name == p))
        });
    }
    chain
}

pub fn effective(profile: &Profile, config: &Config) -> Profile {
    let kind = profile.kind();
    let mut result = profile.clone();
    if kind != ProfileKind::Ssh { result.ssh = None; }
    if kind != ProfileKind::Serial { result.serial = None; }
    if kind != ProfileKind::Socket { result.socket = None; }
    let mut serial = aster_proto::serial::Defaults::default();
    if let Some(name) = profile.group.as_deref().map(str::trim).filter(|g| !g.is_empty()) {
        for group in group_chain(name, config) {
            if let Some(defaults) = kind.defaults(&group.defaults) {
                result.inherit(defaults);
                if let Some(d) = &defaults.serial { serial.inherit(d); }
            }
            fill(&mut result.icon, &group.icon);
            fill(&mut result.color, &group.color);
        }
    }
    if let Some(defaults) = kind.defaults(&config.profile_defaults) {
        result.inherit(defaults);
        if let Some(d) = &defaults.serial { serial.inherit(d); }
    }
    if let Some(spec) = &result.serial {
        if let Some(resolved) = serial.resolve(spec) { result.serial = Some(resolved); }
    }
    if cfg!(windows) && result.is_local() && result.admin == Some(true) {
        result.elevated = true;
    }
    if profile.ssh.as_deref() == Some("") && result.args.is_empty() {
        if let Some(target) = result.ssh.as_deref().and_then(crate::ssh::parse_target) {
            if result.command.is_empty() { result.command = "ssh".into(); }
            result.args = target.args();
        }
    }
    if result.on_exit == OnExit::Inherit {
        result.on_exit = OnExit::Auto;
    }
    result
}

fn fill<T: Clone>(value: &mut Option<T>, fallback: &Option<T>) {
    if value.is_none() {
        value.clone_from(fallback);
    }
}

fn inherit_ssh(options: &mut SshOptions, defaults: &SshOptions) {
    let SshOptions { proxy, auth, forwards, inherit_forwards, forward_agent, files_only, remote_session, reuse_session, user, port, identity_files, keepalive_ms, keepalive_count, ready_timeout_ms, skip_banner, term, remember_cwd, x11, algorithms } = defaults;
    fill(&mut options.proxy, proxy);
    fill(&mut options.auth, auth);
    if options.forwards.is_none() && forwards.is_some() {
        options.forwards.clone_from(forwards);
        options.inherit_forwards = *inherit_forwards;
    }
    fill(&mut options.forward_agent, forward_agent);
    fill(&mut options.files_only, files_only);
    fill(&mut options.remote_session, remote_session);
    fill(&mut options.reuse_session, reuse_session);
    fill(&mut options.user, user);
    fill(&mut options.port, port);
    fill(&mut options.identity_files, identity_files);
    fill(&mut options.keepalive_ms, keepalive_ms);
    fill(&mut options.keepalive_count, keepalive_count);
    fill(&mut options.ready_timeout_ms, ready_timeout_ms);
    fill(&mut options.skip_banner, skip_banner);
    fill(&mut options.term, term);
    fill(&mut options.remember_cwd, remember_cwd);
    fill(&mut options.x11, x11);
    if let Some(aster_proto::ssh::AlgorithmOptions { kex, cipher, mac, host_key, compression }) = algorithms {
        let target = options.algorithms.get_or_insert_default();
        fill(&mut target.kex, kex);
        fill(&mut target.cipher, cipher);
        fill(&mut target.mac, mac);
        fill(&mut target.host_key, host_key);
        fill(&mut target.compression, compression);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExitDecision {
    Close,
    Keep,
    Reconnect,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    #[serde(skip_serializing_if = "crate::logging::Overrides::empty")]
    pub logging: crate::logging::Overrides,
    #[serde(flatten)]
    pub extra: BTreeMap<String, toml::Value>,
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<crate::session::ProfileLayout>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    pub command: String,
    pub args: Vec<String>,
    #[serde(rename = "quick-select-patterns", skip_serializing_if = "Vec::is_empty")]
    pub quick_select_patterns: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub highlights: Vec<crate::highlights::HighlightRule>,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    #[serde(rename = "keep-tab-title", skip_serializing_if = "Option::is_none")]
    pub keep_tab_title: Option<bool>,
    #[serde(rename = "clear-after-connect", skip_serializing_if = "Option::is_none")]
    pub clear_after_connect: Option<bool>,
    #[serde(rename = "clipboard-write", skip_serializing_if = "Option::is_none")]
    pub clipboard_write: Option<crate::config::ClipboardWrite>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh: Option<String>,
    #[serde(default, rename = "ssh-options", skip_serializing_if = "Option::is_none")]
    pub ssh_options: Option<SshOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub socket: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream: Option<Stream>,
    #[serde(rename = "on-exit", skip_serializing_if = "OnExit::is_inherited")]
    pub on_exit: OnExit,
    #[serde(skip)]
    pub builtin: bool,
    #[serde(skip)]
    pub builtin_source: Option<crate::builtin_sources::BuiltinSource>,
    #[serde(skip)]
    pub elevated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub admin: Option<bool>,
    #[serde(rename = "shell-integration", skip_serializing_if = "Option::is_none")]
    pub shell_integration: Option<bool>,
    #[serde(skip)]
    pub hold: bool,
    #[serde(skip)]
    pub private: bool,
    #[serde(skip)]
    pub viewer: bool,
}

impl Profile {
    pub fn new(id: &str, name: &str, command: &str, args: &[&str]) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            command: command.to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            builtin: true,
            ..Self::default()
        }
    }

    pub fn is_local(&self) -> bool {
        self.kind() == ProfileKind::Local
    }

    pub(crate) fn is_telnet(&self) -> bool {
        self.socket.as_deref().and_then(|spec| aster_proto::address::parse(spec).ok()).is_some_and(|address| address.protocol == aster_proto::address::Protocol::Telnet)
    }

    pub(crate) fn is_wsl(&self) -> bool {
        self.id.starts_with("local:wsl") || self.command.rsplit(['/', '\\']).next().is_some_and(|name| name.eq_ignore_ascii_case("wsl.exe") || name.eq_ignore_ascii_case("wsl"))
    }

    pub fn kind(&self) -> ProfileKind {
        if self.layout.is_some() {
            ProfileKind::Layout
        } else if self.ssh.is_some() {
            ProfileKind::Ssh
        } else if self.serial.is_some() {
            ProfileKind::Serial
        } else if self.socket.is_some() {
            ProfileKind::Socket
        } else {
            ProfileKind::Local
        }
    }

    fn inherit(&mut self, defaults: &ProfileDefaults) {
        let ProfileDefaults { logging, env, cwd, scheme, color, keep_tab_title, clear_after_connect, clipboard_write, stream, on_exit, ssh_options, admin, shell_integration, ssh, socket, serial: _ } = defaults;
        fill(&mut self.admin, admin);
        fill(&mut self.shell_integration, shell_integration);
        for (target, fallback) in [(&mut self.ssh, ssh), (&mut self.socket, socket)] {
            if target.as_deref() == Some("") && fallback.is_some() { target.clone_from(fallback); }
        }
        for (key, value) in env {
            self.env.entry(key.clone()).or_insert_with(|| value.clone());
        }
        fill(&mut self.cwd, cwd);
        fill(&mut self.scheme, scheme);
        fill(&mut self.color, color);
        fill(&mut self.keep_tab_title, keep_tab_title);
        fill(&mut self.clear_after_connect, clear_after_connect);
        fill(&mut self.clipboard_write, clipboard_write);
        self.logging.inherit(logging);
        if let Some(stream) = stream {
            self.stream.get_or_insert_default().inherit(stream);
        }
        if let Some(ssh) = ssh_options {
            inherit_ssh(self.ssh_options.get_or_insert_default(), ssh);
        }
        if self.on_exit == OnExit::Inherit {
            self.on_exit = on_exit.unwrap_or(OnExit::Inherit);
        }
    }

    pub(crate) fn exit_decision(&self, code: Option<u32>) -> ExitDecision {
        match self.on_exit {
            OnExit::Close => ExitDecision::Close,
            OnExit::Auto | OnExit::Inherit if code == Some(0) && !self.hold => ExitDecision::Close,
            OnExit::Reconnect if !self.is_local() => ExitDecision::Reconnect,
            _ => ExitDecision::Keep,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputMode {
    #[default]
    Normal,
    Echo,
    Line,
    LineHex,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OutputMode {
    #[default]
    Normal,
    Hex,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Newlines {
    #[default]
    Keep,
    Strip,
    Cr,
    Lf,
    Crlf,
    ImplicitCr,
    ImplicitLf,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Backspace {
    #[default]
    Backspace,
    CtrlH,
    #[serde(rename = "ctrl-?")]
    CtrlQuestion,
    Delete,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoginStep {
    pub expect: String,
    pub send: String,
    pub regex: bool,
    pub optional: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Stream {
    pub timestamps: Option<bool>,
    pub input: Option<InputMode>,
    pub output: Option<OutputMode>,
    pub newlines_in: Option<Newlines>,
    pub newlines_out: Option<Newlines>,
    pub backspace: Option<Backspace>,
    pub login: Option<Vec<LoginStep>>,
}

impl Stream {
    fn inherit(&mut self, defaults: &Self) {
        let Self { input, output, newlines_in, newlines_out, backspace, timestamps, login } = defaults;
        fill(&mut self.input, input);
        fill(&mut self.output, output);
        fill(&mut self.newlines_in, newlines_in);
        fill(&mut self.newlines_out, newlines_out);
        fill(&mut self.backspace, backspace);
        fill(&mut self.timestamps, timestamps);
        fill(&mut self.login, login);
    }

    pub fn input_mode(&self) -> InputMode {
        self.input.unwrap_or_default()
    }

    pub fn options(&self) -> aster_proto::stream::StreamOptions {
        use aster_proto::{input, newline};
        let newlines = |n: Newlines| match n {
            Newlines::Keep => newline::Newlines::Keep,
            Newlines::Strip => newline::Newlines::Strip,
            Newlines::Cr => newline::Newlines::Cr,
            Newlines::Lf => newline::Newlines::Lf,
            Newlines::Crlf => newline::Newlines::CrLf,
            Newlines::ImplicitCr => newline::Newlines::ImplicitCr,
            Newlines::ImplicitLf => newline::Newlines::ImplicitLf,
        };
        aster_proto::stream::StreamOptions {
            input: match self.input_mode() {
                InputMode::Normal => input::InputMode::Normal,
                InputMode::Echo => input::InputMode::LocalEcho,
                InputMode::Line => input::InputMode::Readline,
                InputMode::LineHex => input::InputMode::ReadlineHex,
            },
            timestamps: self.timestamps.unwrap_or(false),
            hex_output: self.output == Some(OutputMode::Hex),
            newlines_in: newlines(self.newlines_in.unwrap_or_default()),
            newlines_out: newlines(self.newlines_out.unwrap_or_default()),
            backspace: match self.backspace.unwrap_or_default() {
                Backspace::Backspace => input::Backspace::Backspace,
                Backspace::CtrlH => input::Backspace::CtrlH,
                Backspace::CtrlQuestion => input::Backspace::CtrlQuestion,
                Backspace::Delete => input::Backspace::Delete,
            },
            login: self.login.as_deref().unwrap_or_default().iter().map(|s| aster_proto::scripts::Script { expect: s.expect.clone(), send: s.send.clone(), regex: s.regex, optional: s.optional }).collect(),
        }
    }
}

#[cfg(test)]
#[path = "../test/profile.rs"]
mod tests;
