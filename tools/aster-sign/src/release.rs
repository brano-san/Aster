use std::io::{BufRead, Read};
use std::path::Path;
use std::fs::File;

const DESCRIPTION_LIMIT: usize = 8 * 1024 * 1024;
const ARCHIVE_LIMIT: u64 = 256 * 1024 * 1024;

pub fn bundle(version: &str, local: &Path, published: Option<&Path>) -> Result<(), String> {
    if version.is_empty() || !version.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_+".contains(&b)) {
        return Err("invalid release version".into());
    }
    for suffix in ["windows.zip", "linux.tar.gz", "windows-setup.exe"] {
        let name = format!("aster-{version}-x86_64-{suffix}");
        let path = local.join(&name);
        let meta = path.symlink_metadata().map_err(|e| format!("{name}: {e}"))?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > ARCHIVE_LIMIT {
            return Err(format!("invalid release file or size: {name}"));
        }
        if let Some(dir) = published {
            let other = dir.join(&name);
            if !identical(&path, &other).map_err(|e| format!("{name}: {e}"))? {
                return Err(format!("release asset differs: {name}"));
            }
        }
    }
    Ok(())
}

fn identical(local: &Path, other: &Path) -> std::io::Result<bool> {
    let mut left = File::open(local)?;
    let mut right = File::open(other)?;
    let mut a = [0; 65536];
    let mut b = [0; 65536];
    loop {
        let n = left.read(&mut a)?;
        if n == 0 { return Ok(right.read(&mut b)? == 0); }
        right.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] { return Ok(false); }
    }
}

pub fn history(manifest: &str, history: impl BufRead, limit: usize) -> Result<String, String> {
    let body = manifest.trim_end().strip_suffix('}').ok_or("invalid manifest")?;
    let comma = if body.trim_end() == "{" { "" } else { "," };
    let mut result = format!("{body}{comma}\"history\":[");
    let end = "]}\n";
    if result.len() + end.len() > limit { return Err("release description too large".into()); }
    let mut separator = "";
    for line in history.lines() {
        let line = line.map_err(|e| e.to_string())?;
        if result.len() + separator.len() + line.len() + end.len() > limit { break; }
        result.push_str(separator);
        result.push_str(&line);
        separator = ",";
    }
    result.push_str(end);
    Ok(result)
}

pub fn description(manifest: &str, entries: &str) -> Result<(), String> {
    let text = std::fs::read_to_string(manifest).map_err(|e| e.to_string())?;
    let input = std::io::BufReader::new(File::open(entries).map_err(|e| e.to_string())?);
    print!("{}", history(&text, input, DESCRIPTION_LIMIT)?);
    Ok(())
}

#[cfg(test)]
#[path = "../test/release.rs"]
mod tests;
