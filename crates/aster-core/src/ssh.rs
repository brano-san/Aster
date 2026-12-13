use crate::app::App;
use crate::panes::PaneId;
use crate::profile::{Profile, SshProxy};

#[derive(Clone, Copy)]
pub enum PasswordUpdate {
    Saved,
    Forgotten,
    MissingUser,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

fn host_ok(h: &str) -> bool {
    !h.is_empty() && !h.starts_with('-') && h.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '%'))
}

pub fn parse_target(text: &str) -> Option<Target> {
    if text.chars().any(char::is_control) { return None; }
    let text = text.trim();
    if text.is_empty() || text.chars().any(char::is_whitespace) {
        return None;
    }
    let (user, rest) = match text.rsplit_once('@') {
        Some((u, r)) if !u.is_empty() && !u.starts_with('-') => (Some(u.to_owned()), r),
        Some(_) => return None,
        None => (None, text),
    };
    let (host, port) = if let Some(inner) = rest.strip_prefix('[') {
        let (host, after) = inner.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p.parse().ok()?),
            None if after.is_empty() => None,
            None => return None,
        };
        (host.to_owned(), port)
    } else if rest.matches(':').count() == 1 {
        let (h, p) = rest.split_once(':')?;
        (h.to_owned(), Some(p.parse().ok()?))
    } else {
        (rest.to_owned(), None)
    };
    host_ok(&host).then_some(Target { user, host, port })
}

impl Target {
    pub fn display(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let base = match &self.user {
            Some(u) => format!("{u}@{host}"),
            None => host,
        };
        match self.port {
            Some(p) => format!("{base}:{p}"),
            None => base,
        }
    }

    pub fn args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(p) = self.port {
            args.push("-p".to_owned());
            args.push(p.to_string());
        }
        args.push(match &self.user {
            Some(u) => format!("{u}@{}", self.host),
            None => self.host.clone(),
        });
        args
    }

    pub fn profile(&self, ssh: &str) -> Profile {
        let name = self.display();
        let mut p = Profile::new(&format!("ssh:{name}"), &name, ssh, &[]);
        p.args = self.args();
        p.icon = Some("ssh".into());
        p.ssh = Some(name);
        p
    }
}

pub fn socket_profile(address: &aster_proto::address::Address) -> Profile {
    let name = address.display();
    let mut p = Profile::new(&format!("socket:{name}"), &name, "", &[]);
    p.socket = Some(name);
    p
}

pub fn host_profile(alias: &str, ssh: &str) -> Profile {
    let mut p = Profile::new(&format!("ssh:{alias}"), &format!("SSH: {alias}"), ssh, &[alias]);
    p.icon = Some("ssh".into());
    if alias.starts_with('-') { p.args.insert(0, "--".into()); }
    p.ssh = Some(alias.to_owned());
    p
}

impl App {
    pub fn system_ssh_proxy_error(&self, pane: PaneId) -> Option<&'static str> {
        let profile = &self.panes.get(&pane)?.profile;
        let proxy = profile.ssh_options.as_ref()?.proxy.as_ref()?;
        (profile.ssh.is_some() && profile.id.starts_with("file-config:")
            && matches!(proxy, SshProxy::Jump { .. } | SshProxy::Socks { .. } | SshProxy::Http { .. }))
            .then(|| crate::i18n::t("This imported SSH profile requires the native client for its proxy"))
    }
}

pub(crate) fn system_shell_in_profile_folder(profile: &Profile) -> Option<Vec<String>> {
    let target = parse_target(profile.ssh.as_deref()?)?;
    let command = profile.command.rsplit(['/', '\\']).next()?;
    if !(command.eq_ignore_ascii_case("ssh") || command.eq_ignore_ascii_case("ssh.exe")) || profile.args.last() != target.args().last() {
        return None;
    }
    let shell = if profile.ssh_options.as_ref().and_then(|o| o.remote_session) == Some(true) { aster_proto::ssh::remote_session_command(&profile.id) } else {
        let cwd = profile.cwd.as_deref().filter(|cwd| cwd.starts_with('/'))?;
        aster_proto::quote::login_shell_in(Some(cwd))?
    };
    let mut args = profile.args.clone();
    args.insert(0, "-t".into());
    args.push(shell);
    Some(args)
}

#[cfg(test)]
#[path = "../test/ssh.rs"]
mod tests;
