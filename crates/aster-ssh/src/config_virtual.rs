use super::{alias_index, blocks, parse_with, resolve_with, HostEntry, Reader};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub struct VirtualIncludes<'a> {
    files: BTreeMap<PathBuf, &'a str>,
}

impl<'a> VirtualIncludes<'a> {
    pub fn new(files: impl IntoIterator<Item = (PathBuf, &'a str)>) -> Self {
        Self { files: files.into_iter().collect() }
    }

    pub(super) fn read(&self, path: &Path) -> Option<&str> {
        self.files.get(path).copied()
    }

    pub(super) fn expand(&self, pattern: &str, mut options: glob::MatchOptions, limit: usize) -> Vec<PathBuf> {
        let Ok(pattern) = glob::Pattern::new(pattern) else { return Vec::new() };
        options.require_literal_separator = true;
        self.files.keys().filter(|path| pattern.matches_path_with(path, options)).take(limit).cloned().collect()
    }

    pub fn parse(&self, text: &str, ssh_dir: &Path, home: &Path) -> Vec<HostEntry> {
        parse_with(text, ssh_dir, home, Reader::Virtual(self))
    }

    pub fn aliases(&self, text: &str, ssh_dir: &Path, home: &Path) -> Vec<String> {
        alias_index(&blocks(text, ssh_dir, home, Reader::Virtual(self), true)).0
    }

    pub fn resolve(&self, text: &str, ssh_dir: &Path, home: &Path, host: &str) -> HostEntry {
        resolve_with(text, ssh_dir, home, Reader::Virtual(self), host)
    }
}
