use crate::config;
use aster_proto::ssh::{AlgorithmOptions, Algorithms, SshAuth, SshOptions, SshProxy, VAULT_IDENTITY_PREFIX};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub identity_files: Vec<PathBuf>,
    pub explicit_identities: bool,
    pub identities_only: bool,
    pub keepalive_ms: u64,
    pub keepalive_count: usize,
    pub ready_timeout_ms: u64,
    pub skip_banner: bool,
    pub term: String,
    pub send_env: Vec<String>,
    pub set_env: std::collections::BTreeMap<String, String>,
    pub remember_cwd: bool,
    pub x11: bool,
    pub algorithms: Algorithms,
    pub proxy_jump: Vec<String>,
    pub proxy_command: Option<String>,
    pub proxy: Option<SshProxy>,
    pub auth: SshAuth,
    pub forward_agent: Option<bool>,
    pub reuse_session: Option<bool>,
    pub agent: Option<String>,
    pub forwards: Vec<crate::forward::Forward>,
    pub forward_errors: Vec<String>,
}

pub fn split(spec: &str) -> (Option<String>, String, Option<u16>) {
    let spec = spec.trim();
    let (user, rest) = match spec.rsplit_once('@') {
        Some((u, r)) if !u.is_empty() => (Some(u.to_owned()), r),
        _ => (None, spec),
    };
    if let Some(inner) = rest.strip_prefix('[') {
        if let Some((host, after)) = inner.split_once(']') {
            let port = after.strip_prefix(':').and_then(|p| p.parse().ok());
            return (user, host.to_owned(), port);
        }
    }
    match rest.split_once(':') {
        Some((host, port)) if !port.contains(':') => (user, host.to_owned(), port.parse().ok()),
        _ => (user, rest.to_owned(), None),
    }
}

pub struct Context<'a> {
    pub config: &'a str,
    pub ssh_dir: &'a Path,
    pub home: &'a Path,
    pub read: &'a dyn Fn(&Path) -> Option<String>,
    pub default_user: &'a str,
    pub default_term: &'a str,
}

pub fn resolve(spec: &str, cx: &Context) -> Destination {
    resolve_options(spec, cx, &SshOptions::default())
}

pub fn try_resolve_file(spec: &str, ssh_dir: &Path, home: &Path, default_term: &str, profile: &SshOptions) -> std::io::Result<Destination> {
    let config = config::read_root(ssh_dir)?;
    let parts = split(spec);
    let entry = config::resolve_disk(&config, ssh_dir, home, &parts.1);
    Ok(resolved(parts, entry, ssh_dir, home, "", default_term, profile))
}

pub fn resolve_options(spec: &str, cx: &Context, profile: &SshOptions) -> Destination {
    let (user, name, port) = split(spec);
    let entry = config::resolve(cx.config, cx.ssh_dir, cx.home, cx.read, &name);
    resolved((user, name, port), entry, cx.ssh_dir, cx.home, cx.default_user, cx.default_term, profile)
}

fn resolved((user, name, port): (Option<String>, String, Option<u16>), entry: config::HostEntry, ssh_dir: &Path, home: &Path, default_user: &str, default_term: &str, profile: &SshOptions) -> Destination {
    let host = entry.host_name.map(|h| h.replace("%h", &name)).unwrap_or_else(|| name.clone());
    let mut identity_files: Vec<PathBuf> = match &profile.identity_files {
        Some(files) => files.iter().map(|f| config::expand_home(f, home)).collect(),
        None => entry.identity_files.into_iter().map(PathBuf::from).collect(),
    };
    let explicit_identities = !identity_files.is_empty();
    if !explicit_identities {
        identity_files = discover_identities(ssh_dir);
    }
    let proxy_jump = entry
        .proxy_jump
        .filter(|j| profile.proxy.is_none() && !j.eq_ignore_ascii_case("none"))
        .map(|j| j.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    let proxy_command = match &profile.proxy {
        Some(SshProxy::Command { command }) => Some(command.clone()),
        Some(_) => None,
        None => entry.proxy_command.filter(|c| !c.eq_ignore_ascii_case("none")),
    };
    let agent = entry.identity_agent.filter(|a| a != "SSH_AUTH_SOCK");
    let mut forwards = Vec::new();
    let mut forward_errors = Vec::new();
    if profile.forwards.is_none() || profile.inherit_forwards {
        for (kind, specs) in [("local", &entry.local_forwards), ("remote", &entry.remote_forwards), ("dynamic", &entry.dynamic_forwards)] {
            for spec in specs {
                match crate::forward::parse(kind, spec) {
                    Ok(f) => forwards.push(f),
                    Err(e) => forward_errors.push(format!("{kind} forward \"{spec}\": {e}")),
                }
            }
        }
    }
    if let Some(rules) = &profile.forwards {
        for (index, rule) in rules.iter().enumerate() {
            match rule.resolve() {
                Ok(forward) if profile.inherit_forwards && forwards.contains(&forward) => {}
                Ok(forward) => forwards.push(forward),
                Err(e) => forward_errors.push(format!("{} forward #{}: {e}", rule.kind.as_str(), index + 1)),
            }
        }
    }
    Destination {
        name,
        host,
        port: profile.port.or(port).or(entry.port).unwrap_or(22),
        user: profile.user.clone().or(user).or(entry.user).unwrap_or_else(|| default_user.to_owned()),
        identity_files,
        explicit_identities,
        identities_only: explicit_identities && entry.identities_only.unwrap_or(false),
        keepalive_ms: profile.keepalive_ms.or(entry.keepalive_ms).unwrap_or(5000),
        keepalive_count: profile.keepalive_count.or(entry.keepalive_count).unwrap_or(10),
        ready_timeout_ms: profile.ready_timeout_ms.or(entry.ready_timeout_ms).unwrap_or(READY_TIMEOUT_MS),
        skip_banner: profile.skip_banner.or(entry.skip_banner).unwrap_or(false),
        term: profile.term.clone().or(entry.term).unwrap_or_else(|| if default_term.is_empty() { "xterm-256color" } else { default_term }.to_owned()),
        send_env: entry.send_env,
        set_env: entry.set_env,
        remember_cwd: profile.remember_cwd.unwrap_or(false),
        x11: profile.x11.or(entry.x11).unwrap_or(false),
        algorithms: resolve_algorithms(profile.algorithms.as_ref(), entry.algorithms),
        proxy_jump,
        proxy_command,
        proxy: profile.proxy.clone(),
        auth: profile.auth.unwrap_or_default(),
        forward_agent: profile.forward_agent.or(entry.forward_agent),
        reuse_session: profile.reuse_session,
        agent,
        forwards,
        forward_errors,
    }
}

fn discover_identities(directory: &Path) -> Vec<PathBuf> {
    let defaults = ["id_ed25519", "id_ecdsa", "id_rsa"];
    let mut identities: Vec<_> = defaults.iter().map(|name| directory.join(name)).filter(|file| file.is_file()).collect();
    let Ok(entries) = std::fs::read_dir(directory) else { return identities };
    let mut additional: Vec<_> = entries.filter_map(Result::ok).filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        if !name.starts_with("id_") || name.to_ascii_lowercase().ends_with(".pub") || defaults.contains(&name.as_str()) { return None; }
        let path = entry.path();
        path.is_file().then_some(path)
    }).collect();
    additional.sort();
    identities.extend(additional);
    identities
}

fn resolve_algorithms(profile: Option<&AlgorithmOptions>, config: AlgorithmOptions) -> Algorithms {
    Algorithms {
        kex: profile.and_then(|p| p.kex.clone()).or(config.kex).unwrap_or_default(),
        cipher: profile.and_then(|p| p.cipher.clone()).or(config.cipher).unwrap_or_default(),
        mac: profile.and_then(|p| p.mac.clone()).or(config.mac).unwrap_or_default(),
        host_key: profile.and_then(|p| p.host_key.clone()).or(config.host_key).unwrap_or_default(),
        compression: profile.and_then(|p| p.compression.clone()).or(config.compression).unwrap_or_default(),
    }
}

fn expand_tokens(template: &str, value: impl Fn(char) -> Option<Option<String>>) -> Option<String> {
    let mut out = String::new();
    let mut chars = template.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('%') | None => out.push('%'),
            Some(token) => match value(token) {
                Some(text) => out.push_str(&text?),
                None => out.extend(['%', token]),
            },
        }
    }
    Some(out)
}

fn proxy_argument(value: &str) -> Option<&str> {
    (!value.is_empty() && !value.starts_with('-') && value.chars().all(|c| c.is_alphanumeric() || ".-_:@+".contains(c))).then_some(value)
}

const READY_TIMEOUT_MS: u64 = 20_000;

impl Destination {
    pub(crate) fn handshake_limit(&self) -> Option<Duration> {
        (self.ready_timeout_ms != 0).then(|| Duration::from_millis(self.ready_timeout_ms))
    }

    pub(crate) fn reply_limit(&self) -> Duration {
        self.handshake_limit().unwrap_or(Duration::from_millis(READY_TIMEOUT_MS))
    }

    pub(crate) fn checked_proxy_command(&self) -> Result<Option<String>, &'static str> {
        self.proxy_command.as_ref().map(|_| self.proxy_command_line().ok_or("invalid proxy command argument")).transpose()
    }

    pub fn environment(&self, local: impl Iterator<Item = (String, String)>) -> std::collections::BTreeMap<String, String> {
        let mut env = std::collections::BTreeMap::from([
            ("COLORTERM".into(), "truecolor".into()), ("TERM_PROGRAM".into(), "Aster".into()),
            ("TERM_PROGRAM_VERSION".into(), env!("CARGO_PKG_VERSION").into()),
        ]);
        if !self.send_env.is_empty() {
            env.extend(local.filter(|(key, _)| key != "TERM" && self.send_env.iter().any(|pattern| config::wildcard_match(pattern, key))));
        }
        env.extend(self.set_env.clone());
        env
    }

    pub fn identities(&self, home: &Path) -> Vec<PathBuf> {
        if !self.explicit_identities { return self.identity_files.clone(); }
        let local_user = std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).ok();
        self.identity_files.iter().map(|path| {
            let template = path.to_str().filter(|text| !text.starts_with(VAULT_IDENTITY_PREFIX));
            let expanded = template.and_then(|text| expand_tokens(text, |token| Some(match token {
                'd' => home.to_str().map(str::to_owned),
                'h' => Some(self.host.clone()),
                'n' => Some(self.name.clone()),
                'p' => Some(self.port.to_string()),
                'r' => Some(self.user.clone()),
                'u' => Some(local_user.clone()?),
                _ => return None,
            })));
            expanded.map_or_else(|| path.clone(), PathBuf::from)
        }).collect()
    }

    pub fn proxy_command_line(&self) -> Option<String> {
        let argument = |value| proxy_argument(value).map(str::to_owned);
        expand_tokens(self.proxy_command.as_ref()?, |token| Some(match token {
            'h' => argument(&self.host),
            'n' => argument(&self.name),
            'p' => Some(self.port.to_string()),
            'r' => argument(&self.user),
            _ => return None,
        }))
    }
}

#[cfg(test)]
#[path = "../test/destination.rs"]
mod tests;
