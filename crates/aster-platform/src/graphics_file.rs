use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

pub fn invalid() -> io::Error { io::Error::other("invalid image file") }

pub fn temporary(path: &Path, root: &Path) -> bool {
    path.strip_prefix(root).ok().is_some_and(|p| p.components().all(|c| matches!(c, std::path::Component::Normal(_)))
        && p.to_string_lossy().contains("tty-graphics-protocol"))
}

pub fn read(file: &File, limit: usize) -> io::Result<Vec<u8>> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > limit as u64 { return Err(invalid()); }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit { return Err(invalid()); }
    Ok(bytes)
}

#[cfg(test)]
#[path = "../test/graphics_file.rs"]
mod tests;
