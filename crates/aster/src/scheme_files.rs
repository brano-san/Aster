use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 1024 * 1024;
const MAX_FILES: usize = 200;

fn read_one(path: &Path) -> (String, Result<String, String>) {
    let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
    let result = std::fs::metadata(path).map_err(|error| error.to_string()).and_then(|metadata| {
        if metadata.len() > MAX_BYTES {
            Err("the file is larger than 1 MB".to_owned())
        } else {
            std::fs::read_to_string(path).map_err(|error| error.to_string())
        }
    });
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
    files.iter().map(|path| read_one(path)).collect()
}

#[cfg(test)]
#[path = "../test/scheme_files.rs"]
mod tests;
