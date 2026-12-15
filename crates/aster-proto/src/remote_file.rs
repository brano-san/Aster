#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub dir: bool,
    pub link: bool,
    pub size: u64,
    pub modified: Option<u64>,
    pub mode: Option<u32>,
}

impl FileEntry {
    pub fn name_key(&self) -> (bool, String, String) {
        (!self.dir, self.name.to_lowercase(), self.name.clone())
    }
}

pub fn sort_by_name(entries: &mut [FileEntry]) {
    entries.sort_by_cached_key(FileEntry::name_key);
}

#[cfg(test)]
#[path = "../test/remote_file.rs"]
mod tests;
