use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use aster_proto::ssh::AlgorithmOptions;

#[path = "config_virtual.rs"]
mod virtual_includes;
pub use virtual_includes::VirtualIncludes;

const MAX_INCLUDE_DEPTH: usize = 16;
const MAX_INCLUDES: usize = 1024;
const MAX_INCLUDE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct Includes {
    names_only: bool,
    active: Vec<PathBuf>,
    count: usize,
    bytes: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostEntry {
    pub alias: String,
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_files: Vec<String>,
    pub identities_only: Option<bool>,
    pub keepalive_ms: Option<u64>,
    pub keepalive_count: Option<usize>,
    pub ready_timeout_ms: Option<u64>,
    pub skip_banner: Option<bool>,
    pub term: Option<String>,
    pub send_env: Vec<String>,
    pub set_env: std::collections::BTreeMap<String, String>,
    pub x11: Option<bool>,
    pub algorithms: AlgorithmOptions,
    pub proxy_jump: Option<String>,
    pub proxy_command: Option<String>,
    pub local_forwards: Vec<String>,
    pub remote_forwards: Vec<String>,
    pub dynamic_forwards: Vec<String>,
    pub forward_agent: Option<bool>,
    pub identity_agent: Option<String>,
}

#[derive(Clone)]
enum Scope {
    Global,
    Hosts(Vec<Vec<String>>),
    Skipped,
}

impl Scope {
    fn conditions(&self) -> &[Vec<String>] {
        if let Self::Hosts(nested) = self { nested } else { &[] }
    }

    fn nested(outer: &[Vec<String>], patterns: Vec<String>) -> Self {
        Self::Hosts(outer.iter().cloned().chain(std::iter::once(patterns)).collect())
    }
}

struct Block {
    scope: Scope,
    options: Vec<(String, String)>,
}

fn blocks(text: &str, ssh_dir: &Path, home: &Path, read: Reader<'_>, names_only: bool) -> Vec<Block> {
    let mut blocks = vec![Block { scope: Scope::Global, options: Vec::new() }];
    collect(text, ssh_dir, home, read, &mut Includes { names_only, ..Includes::default() }, &[], &mut blocks);
    blocks
}

fn alias_index(blocks: &[Block]) -> (Vec<String>, HashMap<&str, usize>) {
    let mut names = Vec::new();
    let mut index = HashMap::new();
    for block in blocks {
        let Some(patterns) = block.scope.conditions().last() else { continue };
        for pattern in patterns.iter().filter(|p| is_plain(p)) {
            index.entry(pattern.as_str()).or_insert_with(|| {
                names.push(pattern.clone());
                names.len() - 1
            });
        }
    }
    (names, index)
}

pub fn aliases(text: &str, ssh_dir: &Path, home: &Path, read: &dyn Fn(&Path) -> Option<String>) -> Vec<String> {
    alias_index(&blocks(text, ssh_dir, home, Reader::Callback(read), true)).0
}

pub(crate) fn read_root(ssh_dir: &Path) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind};
    let path = ssh_dir.join("config");
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(String::new()),
        other => other?,
    };
    let meta = if meta.is_symlink() { path.metadata()? } else { meta };
    let check = |meta: &std::fs::Metadata| {
        if !meta.is_file() { return Err(Error::new(ErrorKind::InvalidData, "SSH config is not a regular file")); }
        if meta.len() > MAX_INCLUDE_BYTES as u64 { return Err(Error::new(ErrorKind::InvalidData, "SSH config exceeds 16 MiB")); }
        Ok(())
    };
    check(&meta)?;
    let file = std::fs::File::open(path)?;
    check(&file.metadata()?)?;
    let mut text = String::new();
    file.take(MAX_INCLUDE_BYTES as u64 + 1).read_to_string(&mut text)?;
    if text.len() > MAX_INCLUDE_BYTES { return Err(Error::new(ErrorKind::InvalidData, "SSH config exceeds 16 MiB")); }
    Ok(text)
}

pub fn aliases_file(ssh_dir: &Path, home: &Path) -> std::io::Result<Vec<String>> {
    let text = read_root(ssh_dir)?;
    Ok(alias_index(&blocks(&text, ssh_dir, home, Reader::Disk, true)).0)
}

#[derive(Clone, Copy)]
enum Reader<'a> {
    Disk,
    Virtual(&'a VirtualIncludes<'a>),
    Callback(&'a dyn Fn(&Path) -> Option<String>),
}

impl Includes {
    fn account(&mut self, length: usize) -> bool {
        if length > MAX_INCLUDE_BYTES - self.bytes {
            self.count = MAX_INCLUDES;
            return false;
        }
        self.bytes += length;
        if self.bytes == MAX_INCLUDE_BYTES { self.count = MAX_INCLUDES; }
        true
    }

    fn read_limited(&mut self, reader: impl Read) -> std::io::Result<Option<Vec<u8>>> {
        let mut bytes = Vec::new();
        let result = reader.take((MAX_INCLUDE_BYTES - self.bytes) as u64 + 1).read_to_end(&mut bytes);
        let within = self.account(bytes.len());
        result?;
        Ok(within.then_some(bytes))
    }

    fn read(&mut self, path: &Path, reader: Reader<'_>) -> Option<String> {
        match reader {
            Reader::Virtual(files) => {
                let text = files.read(path)?;
                self.account(text.len()).then(|| text.to_owned())
            }
            Reader::Callback(read) => {
                let text = read(path)?;
                self.account(text.len()).then_some(text)
            }
            Reader::Disk => {
                let file = std::fs::File::open(path).ok()?;
                let Some(bytes) = self.read_limited(file).ok()? else {
                    tracing::warn!("SSH include byte limit exceeded at {}", path.display());
                    return None;
                };
                String::from_utf8(bytes).ok()
            }
        }
    }
}

pub fn parse(
    text: &str,
    ssh_dir: &Path,
    home: &Path,
    read: &dyn Fn(&Path) -> Option<String>,
) -> Vec<HostEntry> {
    parse_with(text, ssh_dir, home, Reader::Callback(read))
}

fn parse_with(text: &str, ssh_dir: &Path, home: &Path, reader: Reader<'_>) -> Vec<HostEntry> {
    let blocks = blocks(text, ssh_dir, home, reader, false);
    let (names, index) = alias_index(&blocks);
    let mut entries: Vec<_> = names.into_iter().map(|alias| HostEntry { alias, ..HostEntry::default() }).collect();
    let mut seen = vec![usize::MAX; entries.len()];
    let mut set_env = vec![false; entries.len()];
    for (number, block) in blocks.iter().enumerate() {
        if block.options.is_empty() || matches!(block.scope, Scope::Skipped) { continue; }
        if let Some((patterns, outer)) = block.scope.conditions().split_last() {
            if patterns.iter().all(|pattern| is_plain(pattern)) {
                for pattern in patterns {
                    let i = index[pattern.as_str()];
                    if seen[i] == number { continue; }
                    seen[i] = number;
                    if outer.iter().all(|patterns| matches_patterns(patterns, pattern)) { apply_options(block, &mut entries[i], home, &mut set_env[i]); }
                }
                continue;
            }
        }
        for (entry, set) in entries.iter_mut().zip(&mut set_env) {
            if applies(block, &entry.alias) { apply_options(block, entry, home, set); }
        }
    }
    entries
}

pub fn resolve(
    text: &str,
    ssh_dir: &Path,
    home: &Path,
    read: &dyn Fn(&Path) -> Option<String>,
    host: &str,
) -> HostEntry {
    resolve_with(text, ssh_dir, home, Reader::Callback(read), host)
}

pub(crate) fn resolve_disk(text: &str, ssh_dir: &Path, home: &Path, host: &str) -> HostEntry {
    resolve_with(text, ssh_dir, home, Reader::Disk, host)
}

fn resolve_with(text: &str, ssh_dir: &Path, home: &Path, read: Reader<'_>, host: &str) -> HostEntry {
    let mut entry = HostEntry { alias: host.to_owned(), ..HostEntry::default() };
    let mut set_env = false;
    for block in &blocks(text, ssh_dir, home, read, false) {
        if applies(block, host) { apply_options(block, &mut entry, home, &mut set_env); }
    }
    entry
}

fn applies(block: &Block, alias: &str) -> bool {
    match &block.scope {
        Scope::Global => true,
        Scope::Hosts(nested) => nested.iter().all(|patterns| matches_patterns(patterns, alias)),
        Scope::Skipped => false,
    }
}

fn apply_options(block: &Block, entry: &mut HostEntry, home: &Path, set_env: &mut bool) {
    for (key, value) in &block.options {
        if key == "setenv" && std::mem::replace(set_env, true) { continue; }
        apply(entry, key, value, home);
    }
}

fn collect(
    text: &str,
    ssh_dir: &Path,
    home: &Path,
    read: Reader<'_>,
    includes: &mut Includes,
    outer: &[Vec<String>],
    blocks: &mut Vec<Block>,
) {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, rest) = split_key(line);
        let key = key.to_ascii_lowercase();
        match key.as_str() {
            "host" => blocks.push(Block {
                scope: Scope::nested(outer, tokenize(rest)),
                options: Vec::new(),
            }),
            "match" => blocks.push(Block {
                scope: Scope::Skipped,
                options: Vec::new(),
            }),
            "include" => {
                let Some(enclosing) = blocks.last().map(|block| block.scope.clone()) else { continue };
                if matches!(enclosing, Scope::Skipped) || includes.active.len() >= MAX_INCLUDE_DEPTH || includes.count >= MAX_INCLUDES {
                    continue;
                }
                'tokens: for token in tokenize(rest) {
                    if includes.count >= MAX_INCLUDES { break; }
                    let paths = include_paths(&token, ssh_dir, home, MAX_INCLUDES - includes.count, read);
                    if paths.is_empty() { includes.count += 1; }
                    for path in paths {
                        if includes.count >= MAX_INCLUDES { break 'tokens; }
                        includes.count += 1;
                        if includes.active.contains(&path) { continue; }
                        if let Some(content) = includes.read(&path, read) {
                            includes.active.push(path);
                            let before = blocks.len();
                            collect(&content, ssh_dir, home, read, includes, enclosing.conditions(), blocks);
                            includes.active.pop();
                            if blocks.len() > before {
                                blocks.push(Block { scope: enclosing.clone(), options: Vec::new() });
                            }
                        }
                    }
                }
            }
            _ => {
                if includes.names_only { continue; }
                if let Some(block) = blocks.last_mut() {
                    block.options.push((key, rest.to_string()));
                }
            }
        }
    }
}

fn split_key(line: &str) -> (&str, &str) {
    let end = line
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(line.len());
    let key = &line[..end];
    let mut rest = line[end..].trim_start();
    if let Some(stripped) = rest.strip_prefix('=') {
        rest = stripped.trim_start();
    }
    (key, rest.trim_end())
}

fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut has_token = false;
    for c in text.chars() {
        match c {
            '#' if !quoted && !has_token => break,
            '"' => {
                quoted = !quoted;
                has_token = true;
            }
            c if c.is_whitespace() && !quoted => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            c => {
                current.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        tokens.push(current);
    }
    tokens
}

fn resolve_path(token: &str, ssh_dir: &Path, home: &Path) -> PathBuf {
    if let Some(stripped) = token.strip_prefix("~/") {
        home.join(stripped)
    } else if Path::new(token).is_absolute() {
        PathBuf::from(token)
    } else {
        ssh_dir.join(token)
    }
}

fn include_paths(token: &str, ssh_dir: &Path, home: &Path, limit: usize, reader: Reader<'_>) -> Vec<PathBuf> {
    if !token.contains(['*', '?', '[']) {
        return vec![resolve_path(token, ssh_dir, home)];
    }
    #[cfg(test)]
    tests::EXPANSIONS.set(tests::EXPANSIONS.get() + 1);
    let pattern = if Path::new(token).is_absolute() {
        token.to_owned()
    } else {
        let (base, relative) = token.strip_prefix("~/").map_or((ssh_dir, token), |path| (home, path));
        let Some(base) = base.to_str() else { return Vec::new() };
        Path::new(&glob::Pattern::escape(base)).join(relative).to_string_lossy().into_owned()
    };
    let options = glob::MatchOptions { require_literal_leading_dot: true, ..glob::MatchOptions::new() };
    if let Reader::Virtual(files) = reader {
        return files.expand(&pattern, options, limit);
    }
    glob::glob_with(&pattern, options).into_iter().flatten().filter_map(Result::ok).filter(|path| path.is_file()).take(limit).collect()
}

fn is_plain(pattern: &str) -> bool {
    !pattern.is_empty() && !pattern.contains(['*', '?', '!'])
}

fn matches_patterns(patterns: &[String], alias: &str) -> bool {
    let mut positive = false;
    for pattern in patterns {
        if let Some(negated) = pattern.strip_prefix('!') {
            if wildcard_match(negated, alias) {
                return false;
            }
        } else if wildcard_match(pattern, alias) {
            positive = true;
        }
    }
    positive
}

pub(crate) fn wildcard_match(pattern: &str, text: &str) -> bool {
    if !pattern.contains(['*', '?']) { return pattern == text; }
    if let Some(prefix) = pattern.strip_suffix('*') {
        if !prefix.contains(['*', '?']) { return text.starts_with(prefix); }
    }
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || (pattern[p] != '*' && pattern[p] == text[t]))
        {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

fn apply(entry: &mut HostEntry, key: &str, value: &str, home: &Path) {
    let tokens = tokenize(value);
    let first = tokens.first().cloned();
    match key {
        "hostname" => set_once(&mut entry.host_name, first),
        "user" => set_once(&mut entry.user, first),
        "port" => {
            if entry.port.is_none() {
                entry.port = first.and_then(|token| token.parse::<u16>().ok());
            }
        }
        "serveraliveinterval" => set_once(&mut entry.keepalive_ms, seconds_to_ms(first.as_deref())),
        "serveralivecountmax" => set_once(&mut entry.keepalive_count, first.and_then(|n| n.parse().ok())),
        "connecttimeout" => set_once(&mut entry.ready_timeout_ms, seconds_to_ms(first.as_deref())),
        "loglevel" => set_once(&mut entry.skip_banner, first.map(|s| s.eq_ignore_ascii_case("quiet"))),
        "sendenv" => {
            for token in tokens {
                if let Some(remove) = token.strip_prefix('-') { entry.send_env.retain(|name| !wildcard_match(remove, name)); }
                else { entry.send_env.push(token); }
            }
        }
        "setenv" => {
            for token in tokens {
                if let Some((name, value)) = token.split_once('=').filter(|(name, _)| !name.is_empty()) {
                    if name == "TERM" { set_once(&mut entry.term, Some(value.to_owned())); }
                    else { entry.set_env.entry(name.to_owned()).or_insert_with(|| value.to_owned()); }
                }
            }
        }
        "forwardx11" => set_once(&mut entry.x11, yes_no(first.as_deref())),
        "kexalgorithms" => set_once(&mut entry.algorithms.kex, names(first.as_deref())),
        "ciphers" => set_once(&mut entry.algorithms.cipher, names(first.as_deref())),
        "macs" => set_once(&mut entry.algorithms.mac, names(first.as_deref())),
        "hostkeyalgorithms" => set_once(&mut entry.algorithms.host_key, names(first.as_deref())),
        "compression" => {
            let order = yes_no(first.as_deref()).map(|yes| if yes { vec!["zlib@openssh.com".into(), "zlib".into(), "none".into()] } else { vec!["none".into()] });
            set_once(&mut entry.algorithms.compression, order);
        }
        "proxyjump" if entry.proxy_command.is_none() => set_once(&mut entry.proxy_jump, (!tokens.is_empty()).then(|| tokens.concat())),
        "proxycommand" if entry.proxy_jump.is_none() => {
            if !value.is_empty() {
                set_once(&mut entry.proxy_command, Some(value.to_string()));
            }
        }
        "identityfile" => {
            if let Some(token) = first {
                entry.identity_files.push(expand_home(&token, home).to_string_lossy().into_owned());
            }
        }
        "identitiesonly" => set_once(&mut entry.identities_only, yes_no(first.as_deref())),
        "forwardagent" => {
            if entry.forward_agent.is_none() {
                entry.forward_agent = first.map(|t| t.eq_ignore_ascii_case("yes"));
            }
        }
        "identityagent" => {
            let expanded = first.map(|token| match token.strip_prefix("~/") {
                Some(stripped) => home.join(stripped).to_string_lossy().into_owned(),
                None => token,
            });
            set_once(&mut entry.identity_agent, expanded);
        }
        "localforward" => push_forward(&mut entry.local_forwards, &tokens),
        "remoteforward" => push_forward(&mut entry.remote_forwards, &tokens),
        "dynamicforward" => push_forward(&mut entry.dynamic_forwards, &tokens),
        _ => {}
    }
}

pub(crate) fn expand_home(token: &str, home: &Path) -> PathBuf {
    token.strip_prefix("~/").map(|p| home.join(p)).unwrap_or_else(|| PathBuf::from(token))
}

fn seconds_to_ms(value: Option<&str>) -> Option<u64> {
    let mut rest = value.filter(|text| !text.is_empty())?;
    let mut total = 0u64;
    while !rest.is_empty() {
        let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let mut tail = rest[end..].chars();
        let unit = match tail.next().map(|c| c.to_ascii_lowercase()) {
            None | Some('s') => 1,
            Some('m') => 60,
            Some('h') => 60 * 60,
            Some('d') => 24 * 60 * 60,
            Some('w') => 7 * 24 * 60 * 60,
            Some(_) => return None,
        };
        total = total.checked_add(rest[..end].parse::<u64>().ok()?.checked_mul(unit)?)?;
        rest = tail.as_str();
    }
    total.checked_mul(1000)
}

fn names(value: Option<&str>) -> Option<Vec<String>> {
    let value = value?;
    if value.starts_with(['+', '-', '^']) {
        return Some(vec![value.to_owned()]);
    }
    Some(value.split(',').filter(|s| !s.is_empty()).map(str::to_owned).collect())
}

fn yes_no(value: Option<&str>) -> Option<bool> {
    match value?.to_ascii_lowercase().as_str() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

fn set_once<T>(slot: &mut Option<T>, value: Option<T>) {
    if slot.is_none() {
        *slot = value;
    }
}

fn push_forward(target: &mut Vec<String>, tokens: &[String]) {
    if !tokens.is_empty() {
        target.push(tokens.join(" "));
    }
}

#[cfg(test)]
#[path = "../test/config.rs"]
mod tests;
