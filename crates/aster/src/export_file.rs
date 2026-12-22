use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

fn unused(dir: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    let mut path = dir.join(name);
    let mut number = 1u64;
    loop {
        match File::create_new(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => number += 1,
            result => return result.map(|file| (path, file)),
        }
        path.set_file_name(numbered(name, number));
    }
}

fn numbered(name: &str, number: u64) -> String {
    match name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()) {
        Some((stem, extension)) => format!("{stem}-{number}.{extension}"),
        None => format!("{name}-{number}"),
    }
}

pub fn create(dir: &Path, name: &str, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let (path, mut file) = unused(dir, name)?;
    let result = write(&mut file);
    drop(file);
    if let Err(error) = result {
        let _ = std::fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}

#[cfg(test)]
#[path = "../test/export_file.rs"]
mod tests;
