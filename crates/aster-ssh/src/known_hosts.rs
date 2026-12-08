use russh::keys::PublicKey;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Known {
    Trusted,
    Unknown,
    Changed { line: usize },
}

pub(crate) fn check(host: &str, port: u16, key: &PublicKey, path: &Path) -> Result<Known, russh::keys::Error> {
    let entries = russh::keys::known_hosts::known_host_keys_path(host, port, path)?;
    if entries.iter().any(|(_, recorded)| recorded.key_data() == key.key_data()) {
        return Ok(Known::Trusted);
    }
    let lines = file_lines(path);
    Ok(entries.iter().find(|(_, recorded)| recorded.algorithm() == key.algorithm())
        .map_or(Known::Unknown, |(index, _)| Known::Changed { line: real_line(&lines, *index) }))
}

pub(crate) fn replace(host: &str, port: u16, key: &PublicKey, path: &Path) -> Result<(), russh::keys::Error> {
    let entries = russh::keys::known_hosts::known_host_keys_path(host, port, path)?;
    let lines = file_lines(path);
    let stale: Vec<usize> = entries.iter().filter(|(_, recorded)| recorded.algorithm() == key.algorithm() && recorded.key_data() != key.key_data()).map(|(index, _)| real_line(&lines, *index)).collect();
    if !stale.is_empty() {
        let kept: Vec<u8> = lines.iter().enumerate().filter(|(number, _)| !stale.contains(&(number + 1))).flat_map(|(_, line)| line.iter().copied()).collect();
        let temp = path.with_file_name(format!("{}.aster-new", path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default()));
        std::fs::write(&temp, kept)?;
        if let Err(error) = std::fs::rename(&temp, path) {
            let _ = std::fs::remove_file(&temp);
            return Err(error.into());
        }
    }
    russh::keys::known_hosts::learn_known_hosts_path(host, port, key, path)
}

fn file_lines(path: &Path) -> Vec<Vec<u8>> {
    std::fs::read(path).map(|bytes| bytes.split_inclusive(|&b| b == b'\n').map(<[u8]>::to_vec).collect()).unwrap_or_default()
}

fn real_line(lines: &[Vec<u8>], index: usize) -> usize {
    lines.iter().enumerate().filter(|(_, line)| line.first() != Some(&b'#')).nth(index.saturating_sub(1)).map_or(index, |(number, _)| number + 1)
}

#[cfg(test)]
#[path = "../test/known_hosts.rs"]
mod tests;
