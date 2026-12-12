use aster_core::profile::Profile;
use serde::Deserialize;
use std::collections::BTreeMap;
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
    let mut seen = Vec::new();
    file.profiles.into_iter().filter(|profile| !profile.name.trim().is_empty() && profile.layout.is_none()).map(|mut profile| {
        if profile.id.trim().is_empty() {
            profile.id = format!("file:{}:{}", slug(stem), slug(&profile.name));
        }
        if seen.contains(&profile.id) {
            return Err(format!("duplicate profile id {}", profile.id));
        }
        seen.push(profile.id.clone());
        profile.builtin = true;
        profile.builtin_source = Some(aster_core::builtin_sources::BuiltinSource::ProfileFiles);
        profile.elevated = false;
        profile.hold = false;
        Ok(profile)
    }).collect()
}

#[derive(Default)]
pub struct ProfileFiles {
    cache: BTreeMap<PathBuf, Vec<Profile>>,
    pub errors: Vec<String>,
}

impl ProfileFiles {
    pub fn start(mut self, dir: Option<PathBuf>, publish: impl Fn(Vec<Profile>) + Send + 'static) -> std::io::Result<crossbeam_channel::Sender<()>> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::Builder::new().name("aster-profile-files".into()).spawn(move || {
            while rx.recv().is_ok() {
                let profiles = self.load(dir.as_deref());
                for error in &self.errors { tracing::warn!("profiles.d: {error}"); }
                publish(profiles);
            }
        })?;
        Ok(tx)
    }

    pub fn load(&mut self, dir: Option<&Path>) -> Vec<Profile> {
        self.errors.clear();
        let mut files: Vec<PathBuf> = dir.and_then(|dir| std::fs::read_dir(dir).ok()).map(|entries| {
            entries.filter_map(Result::ok).map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))).collect()
        }).unwrap_or_default();
        files.sort();
        files.truncate(MAX_FILES);
        let mut next = BTreeMap::new();
        for path in files {
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let text = std::fs::metadata(&path).ok().filter(|m| m.len() <= MAX_BYTES).and_then(|_| std::fs::read_to_string(&path).ok());
            let parsed = text.ok_or_else(|| "the file cannot be read or is larger than 256 KB".to_owned()).and_then(|text| parse(&stem, &text));
            match parsed {
                Ok(profiles) => {
                    next.insert(path, profiles);
                }
                Err(error) => {
                    self.errors.push(format!("{name}: {error}"));
                    if let Some(previous) = self.cache.remove(&path) {
                        next.insert(path, previous);
                    }
                }
            }
        }
        self.cache = next;
        let mut out: Vec<Profile> = Vec::new();
        for profile in self.cache.values().flatten() {
            if !out.iter().any(|existing| existing.id == profile.id) {
                out.push(profile.clone());
            }
        }
        out
    }
}

#[cfg(test)]
#[path = "../test/profile_files.rs"]
mod tests;
