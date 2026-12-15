use aster_core::profile::Profile;
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

const MAX_FILES: usize = 100;
const MAX_BYTES: u64 = 256 * 1024;

#[derive(Default, Deserialize)]
struct ProfileFile {
    #[serde(default)]
    profiles: Vec<Profile>,
}

fn slug(text: &str) -> String {
    text.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect::<String>().trim_matches('-').to_owned()
}

pub fn parse(stem: &str, text: &str) -> Result<Vec<Profile>, String> {
    let file: ProfileFile = toml::from_str(text).map_err(|error| error.message().to_owned())?;
    let mut seen = HashSet::new();
    file.profiles.into_iter().filter(|profile| !profile.name.trim().is_empty() && profile.layout.is_none()).map(|mut profile| {
        if profile.id.trim().is_empty() {
            profile.id = format!("file:{}:{}", slug(stem), slug(&profile.name));
        }
        if !seen.insert(profile.id.clone()) {
            return Err(format!("duplicate profile id {}", profile.id));
        }
        profile.builtin = true;
        profile.builtin_source = Some(aster_core::builtin_sources::BuiltinSource::ProfileFiles);
        profile.elevated = false;
        profile.hold = false;
        Ok(profile)
    }).collect()
}

struct Cached {
    digest: [u8; 32],
    profiles: Vec<Profile>,
}

fn read_profile(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    if !file.metadata()?.is_file() { return Err(std::io::ErrorKind::InvalidInput.into()); }
    let mut text = String::new();
    file.take(MAX_BYTES + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_BYTES { return Err(std::io::ErrorKind::InvalidData.into()); }
    Ok(text)
}

#[derive(Default)]
pub struct ProfileFiles {
    cache: BTreeMap<PathBuf, Cached>,
    pub errors: Vec<String>,
    #[cfg(test)]
    reads: usize,
    #[cfg(test)]
    parses: usize,
}

impl ProfileFiles {
    pub fn start(mut self, dir: Option<PathBuf>, publish: impl Fn(Vec<Profile>) + Send + 'static) -> std::io::Result<crossbeam_channel::Sender<()>> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::Builder::new().name("aster-profile-files".into()).spawn(move || {
            while rx.recv().is_ok() {
                let profiles = self.refresh(dir.as_deref());
                for error in &self.errors { tracing::warn!("profiles.d: {error}"); }
                if let Some(profiles) = profiles { publish(profiles); }
            }
        })?;
        Ok(tx)
    }

    fn refresh(&mut self, dir: Option<&Path>) -> Option<Vec<Profile>> {
        self.scan(dir).then(|| self.profiles())
    }

    pub fn load(&mut self, dir: Option<&Path>) -> Vec<Profile> {
        self.scan(dir);
        self.profiles()
    }

    fn scan(&mut self, dir: Option<&Path>) -> bool {
        self.errors.clear();
        let paths = match dir.map(std::fs::read_dir).transpose() {
            Ok(Some(entries)) => return self.update(entries.map(|entry| entry.map(|file| file.path()))),
            Ok(None) => Vec::new(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => { self.errors.push(e.to_string()); return false; }
        };
        self.update(paths)
    }

    fn update(&mut self, entries: impl IntoIterator<Item = std::io::Result<PathBuf>>) -> bool {
        use sha2::{Digest, Sha256};
        let mut files = Vec::new();
        for entry in entries {
            let path = match entry {
                Ok(path) => path,
                Err(error) => { self.errors.push(error.to_string()); return false; }
            };
            if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("toml")) { files.push(path); }
        }
        files.sort();
        files.truncate(MAX_FILES);
        let before = self.cache.len();
        self.cache.retain(|path, _| files.binary_search(path).is_ok());
        let mut changed = self.cache.len() != before;
        for path in files {
            #[cfg(test)]
            { self.reads += 1; }
            let text = match read_profile(&path) {
                Ok(text) => text,
                Err(e) => {
                    self.errors.push(format!("{}: {e}", path.display()));
                    continue;
                }
            };
            let digest: [u8; 32] = Sha256::digest(text.as_bytes()).into();
            let last = self.cache.get(&path);
            if last.is_some_and(|entry| entry.digest == digest) { continue; }
            #[cfg(test)]
            { self.parses += 1; }
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            match parse(&stem, &text) {
                Ok(profiles) => {
                    changed |= last.is_none_or(|entry| entry.profiles != profiles);
                    self.cache.insert(path, Cached { digest, profiles });
                }
                Err(error) => self.errors.push(format!("{}: {error}", path.file_name().unwrap_or_default().to_string_lossy())),
            }
        }
        changed
    }

    fn profiles(&self) -> Vec<Profile> {
        let mut seen = HashSet::new();
        self.cache.values().flat_map(|file| &file.profiles)
            .filter(|profile| seen.insert(&profile.id)).cloned().collect()
    }
}

#[cfg(test)]
#[path = "../test/profile_files.rs"]
mod tests;
