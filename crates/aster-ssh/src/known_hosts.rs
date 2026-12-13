use russh::keys::PublicKey;
use std::path::Path;
use std::fs;
use std::io::{self, Write};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Known {
    Trusted,
    Unknown,
    Changed { line: usize, snapshot: Vec<u8> },
}

pub(crate) fn check(host: &str, port: u16, key: &PublicKey, path: &Path) -> Result<Known, russh::keys::Error> {
    let entries = russh::keys::known_hosts::known_host_keys_path(host, port, path)?;
    if entries.iter().any(|(_, recorded)| recorded.key_data() == key.key_data()) {
        return Ok(Known::Trusted);
    }
    let Some((index, _)) = entries.iter().find(|(_, recorded)| recorded.algorithm() == key.algorithm()) else { return Ok(Known::Unknown) };
    let snapshot = fs::read(path)?;
    let line = real_line(&snapshot, *index);
    Ok(Known::Changed { line, snapshot })
}

fn address(host: &str, port: u16) -> io::Result<String> {
    if host.is_empty() || host.chars().any(|c| c.is_control() || c.is_whitespace() || ",*?!#|@".contains(c)) {
        return Err(io::Error::other("invalid host name"));
    }
    Ok(if port == 22 { host.to_owned() } else { format!("[{host}]:{port}") })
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
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".aster-write");
    let temp = path.with_file_name(name);
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.write(true).create_new(true).open(&temp)?;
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
                Known::Changed { .. } => return Err(io::Error::other("host key file changed").into()),
                Known::Unknown => {}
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
    let entries = russh::keys::known_hosts::known_host_keys_path(host, port, path)?;
    let stale: Vec<usize> = entries.iter().filter(|(_, recorded)| recorded.algorithm() == key.algorithm() && recorded.key_data() != key.key_data()).map(|(index, _)| real_line(snapshot, *index)).collect();
    if stale.is_empty() { return Err(io::Error::other("host key file changed").into()); }
    let mut kept = Vec::new();
    for (number, line) in snapshot.split_inclusive(|&b| b == b'\n').enumerate() {
        if !stale.contains(&(number + 1)) {
            kept.extend_from_slice(line);
            continue;
        }
        let end = line.iter().position(u8::is_ascii_whitespace).unwrap_or(line.len());
        let names = std::str::from_utf8(&line[..end]).map_err(io::Error::other)?;
        if names.starts_with("|1|") && !names.contains(',') { continue; }
        let aliases: Vec<_> = names.split(',').filter(|s| *s != name).collect();
        if aliases.len() == names.split(',').count() { return Err(io::Error::other("ambiguous host key entry").into()); }
        if !aliases.is_empty() {
            kept.extend_from_slice(aliases.join(",").as_bytes());
            kept.extend_from_slice(&line[end..]);
        }
    }
    append_entry(&mut kept, &name, key)?;
    publish(path, snapshot, &kept)?;
    Ok(())
}

fn real_line(bytes: &[u8], index: usize) -> usize {
    bytes.split_inclusive(|&b| b == b'\n').enumerate().filter(|(_, line)| line.first() != Some(&b'#')).nth(index.saturating_sub(1)).map_or(index, |(number, _)| number + 1)
}

#[cfg(test)]
#[path = "../test/known_hosts.rs"]
mod tests;
