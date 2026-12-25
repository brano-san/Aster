use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 1024 * 1024;
const MAX_FILES: usize = 200;
const BATCH_BYTES: u64 = 16 * MAX_BYTES;

fn read_one(path: &Path, remaining: &mut u64) -> (String, Result<String, String>) {
    let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
    use std::io::Read;
    let result = (|| {
        let file = std::fs::File::open(path)?;
        let metadata = file.metadata()?;
        let limit = MAX_BYTES.min(*remaining);
        let oversized = || std::io::Error::other(if limit < MAX_BYTES { "the import exceeds 16 MB" } else { "the file is larger than 1 MB" });
        if !metadata.is_file() { return Err(std::io::ErrorKind::InvalidInput.into()); }
        if metadata.len() > limit { return Err(oversized()); }
        let mut text = String::new();
        file.take(limit + 1).read_to_string(&mut text)?;
        if text.len() as u64 > limit { return Err(oversized()); }
        *remaining -= text.len() as u64;
        Ok(text)
    })().map_err(|error| aster_core::i18n::io_error(&error));
    (name, result)
}

fn folder_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).map(|entries| {
        entries.filter_map(Result::ok).map(|entry| entry.path()).filter(|path| path.is_file()).collect()
    }).unwrap_or_default();
    files.sort();
    files.truncate(MAX_FILES);
    files
}

pub fn read(paths: Vec<String>, folder: Option<&Path>, open_folder: impl Fn(&Path)) -> Vec<(String, Result<String, String>)> {
    let files: Vec<PathBuf> = if paths.is_empty() {
        let Some(folder) = folder else { return Vec::new() };
        let _ = std::fs::create_dir_all(folder);
        let files = folder_files(folder);
        if files.is_empty() {
            open_folder(folder);
        }
        files
    } else {
        paths.into_iter().map(PathBuf::from).flat_map(|path| if path.is_dir() { folder_files(&path) } else { vec![path] }).take(MAX_FILES).collect()
    };
    let mut remaining = BATCH_BYTES;
    files.iter().map(|path| read_one(path, &mut remaining)).collect()
}

#[cfg(test)]
#[path = "../test/scheme_files.rs"]
mod tests;
