use russh::keys::PublicKey;
use crate::config::wildcard_match;
use crate::host_name_hash;
use std::path::Path;
use std::fs;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};

const BYTE_ORDER_MARK: &[u8] = "\u{feff}".as_bytes();

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Known {
    Trusted,
    Unknown,
    OtherType { line: usize, algorithm: String },
    Revoked { line: usize },
    Changed { line: usize, snapshot: Vec<u8> },
}

struct Entry {
    line: usize,
    revoked: bool,
    key: PublicKey,
}

fn entries(host: &str, port: u16, contents: &[u8]) -> Result<Vec<Entry>, russh::keys::Error> {
    let text = std::str::from_utf8(contents).map_err(io::Error::other)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let name = host_name(host, port);
    let mut found = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let mut fields = line.split_ascii_whitespace().peekable();
        let revoked = match fields.peek() {
            Some(&"@revoked") => fields.next().is_some(),
            Some(first) if first.starts_with(['#', '@']) => continue,
            _ => false,
        };
        let unreadable = || io::Error::other(format!("line {} revokes a key but cannot be read", index + 1));
        let Some(names) = fields.next() else {
            if revoked { return Err(unreadable().into()); }
            continue;
        };
        if revoked && has_unreadable_name(names) { return Err(unreadable().into()); }
        if !names_match(names, &name) { continue; }
        let (Some(_), Some(key)) = (fields.next(), fields.next()) else {
            if revoked { return Err(unreadable().into()); }
            continue;
        };
        found.push(Entry { line: index + 1, revoked, key: russh::keys::parse_public_key_base64(key)? });
    }
    Ok(found)
}

fn has_unreadable_name(names: &str) -> bool {
    names.split(',').any(|name| name.starts_with('|') && host_name_hash::matches(name, "").is_none())
}

fn names_match(names: &str, host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    let mut matched = false;
    for name in names.split(',') {
        if name.starts_with("|1|") {
            matched |= [host, &lower].into_iter().any(|host| host_name_hash::matches(name, host) == Some(true));
            continue;
        }
        let (negated, pattern) = name.strip_prefix('!').map_or((false, name), |pattern| (true, pattern));
        if !wildcard_match(&pattern.to_ascii_lowercase(), &lower) { continue; }
        if negated { return false; }
        matched = true;
    }
    matched
}

pub(crate) fn check(host: &str, port: u16, key: &PublicKey, path: &Path) -> Result<Known, russh::keys::Error> {
    let snapshot = match fs::read(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Known::Unknown),
        other => other?,
    };
    let entries = entries(host, port, &snapshot)?;
    let same = |entry: &&Entry| entry.key.key_data() == key.key_data();
    if let Some(entry) = entries.iter().filter(|entry| entry.revoked).find(same) {
        return Ok(Known::Revoked { line: entry.line });
    }
    let mut plain = entries.iter().filter(|entry| !entry.revoked);
    if plain.clone().any(|entry| same(&entry)) { return Ok(Known::Trusted); }
    if let Some(entry) = plain.clone().find(|entry| entry.key.algorithm() == key.algorithm()) {
        return Ok(Known::Changed { line: entry.line, snapshot });
    }
    Ok(plain.next().map_or(Known::Unknown, |entry| Known::OtherType { line: entry.line, algorithm: entry.key.algorithm().to_string() }))
}

fn host_name(host: &str, port: u16) -> String {
    if port == 22 { host.to_owned() } else { format!("[{host}]:{port}") }
}

fn address(host: &str, port: u16) -> io::Result<String> {
    if host.is_empty() || host.chars().any(|c| c.is_control() || c.is_whitespace() || ",*?!#|@".contains(c)) {
        return Err(io::Error::other("invalid host name"));
    }
    Ok(host_name(host, port))
}

fn append_entry(contents: &mut Vec<u8>, name: &str, key: &PublicKey) -> io::Result<()> {
    let encoded = key.to_openssh().map_err(io::Error::other)?;
    let mut fields = encoded.split_whitespace();
    let (Some(kind), Some(data)) = (fields.next(), fields.next()) else { return Err(io::Error::other("invalid host key")) };
    if !contents.is_empty() && !contents.ends_with(b"\n") { contents.push(b'\n'); }
    writeln!(contents, "{name} {kind} {data}")
}

fn publish(path: &Path, snapshot: &[u8], contents: &[u8]) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() { return Err(io::Error::other("invalid host key file")); }
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.write(true).create_new(true);
    let (temp, mut file) = loop {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let mut name = path.file_name().unwrap_or_default().to_owned();
        name.push(format!(".aster-write-{}-{}", std::process::id(), SEQUENCE.fetch_add(1, Ordering::Relaxed)));
        let temp = path.with_file_name(name);
        match options.open(&temp) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            file => break (temp, file?),
        }
    };
    let result = (|| {
        file.write_all(contents)?;
        file.set_permissions(meta.permissions())?;
        file.sync_all()?;
        drop(file);
        if fs::read(path)? != snapshot { return Err(io::Error::other("host key file changed")); }
        fs::rename(&temp, path)
    })();
    if result.is_err() { let _ = fs::remove_file(temp); }
    result
}

pub(crate) fn learn(host: &str, port: u16, key: &PublicKey, path: &Path) -> Result<(), russh::keys::Error> {
    let name = address(host, port)?;
    match fs::read(path) {
        Ok(snapshot) => {
            match check(host, port, key, path)? {
                Known::Trusted => return Ok(()),
                Known::Revoked { .. } => return Err(io::Error::other("host key is revoked").into()),
                Known::Changed { .. } => return Err(io::Error::other("host key file changed").into()),
                Known::Unknown | Known::OtherType { .. } => {}
            }
            let mut contents = snapshot.clone();
            append_entry(&mut contents, &name, key)?;
            publish(path, &snapshot, &contents)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut contents = Vec::new();
            append_entry(&mut contents, &name, key)?;
            let mut options = fs::OpenOptions::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.write(true).create_new(true).open(path)?;
            file.write_all(&contents)?;
            file.sync_all()?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

pub(crate) fn replace(host: &str, port: u16, key: &PublicKey, path: &Path, snapshot: &[u8]) -> Result<(), russh::keys::Error> {
    let name = address(host, port)?;
    let entries = entries(host, port, snapshot)?;
    if entries.iter().any(|entry| entry.revoked && entry.key.key_data() == key.key_data()) { return Err(io::Error::other("host key is revoked").into()); }
    let stale: Vec<usize> = entries.iter().filter(|entry| !entry.revoked && entry.key.algorithm() == key.algorithm() && entry.key.key_data() != key.key_data()).map(|entry| entry.line).collect();
    if stale.is_empty() { return Err(io::Error::other("host key file changed").into()); }
    let (mark, lines) = snapshot.split_at(if snapshot.starts_with(BYTE_ORDER_MARK) { BYTE_ORDER_MARK.len() } else { 0 });
    let mut kept = mark.to_vec();
    for (number, line) in lines.split_inclusive(|&b| b == b'\n').enumerate() {
        if !stale.contains(&(number + 1)) {
            kept.extend_from_slice(line);
            continue;
        }
        let start = line.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(line.len());
        let end = line[start..].iter().position(u8::is_ascii_whitespace).map_or(line.len(), |length| start + length);
        let names = std::str::from_utf8(&line[start..end]).map_err(io::Error::other)?;
        if names.starts_with("|1|") && !names.contains(',') { continue; }
        let aliases = names.split(',').filter(|s| !s.eq_ignore_ascii_case(&name)).collect::<Vec<_>>().join(",");
        if names_match(&aliases, &name) { return Err(io::Error::other("ambiguous host key entry").into()); }
        if !aliases.is_empty() {
            kept.extend_from_slice(&line[..start]);
            kept.extend_from_slice(aliases.as_bytes());
            kept.extend_from_slice(&line[end..]);
        }
    }
    append_entry(&mut kept, &name, key)?;
    publish(path, snapshot, &kept)?;
    Ok(())
}

#[cfg(test)]
#[path = "../test/known_hosts.rs"]
mod tests;
