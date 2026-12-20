use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct Registry {
    editors: Mutex<HashMap<String, (u64, usize)>>,
    active: Mutex<HashMap<Arc<String>, bool>>,
}

pub(super) struct Writing<'a> {
    registry: &'a Registry,
    path: Arc<String>,
    tree: bool,
}

impl Drop for Writing<'_> {
    fn drop(&mut self) { self.registry.active.lock().unwrap().remove(&self.path); }
}

#[derive(Default)]
pub(super) struct Batch<'a> {
    guard: Option<Writing<'a>>,
    dirty: bool,
}

impl<'a> Batch<'a> {
    pub fn new(guard: Writing<'a>) -> Self {
        Self { guard: Some(guard), dirty: false }
    }

    pub async fn apply(&mut self, operation: impl std::future::Future<Output = Result<(), russh_sftp::client::error::Error>>) -> Result<(), russh_sftp::client::error::Error> {
        let previous = self.dirty;
        self.dirty = true;
        let result = operation.await;
        if let Err(e) = &result { self.dirty = previous || crate::sftp_publish::uncertain(e); }
        result
    }
}

impl Drop for Batch<'_> {
    fn drop(&mut self) {
        if self.dirty {
            if let Some(guard) = &self.guard { guard.changed(); }
        }
    }
}

fn key(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let absolute = path.starts_with('/');
    if absolute { out.push('/'); }
    for part in path.split('/') {
        match part {
            "" | "." => continue,
            ".." if !out.is_empty() && out.rsplit('/').next() != Some("..") => {
                let end = out.rfind('/').unwrap_or(0).max(usize::from(absolute));
                out.truncate(end);
                continue;
            }
            _ => {}
        }
        if !out.is_empty() && out != "/" { out.push('/'); }
        out.push_str(part);
    }
    out
}

fn below(path: &str, parent: &str) -> bool {
    if parent.is_empty() { return !path.starts_with('/'); }
    if parent == "/" { return path.starts_with('/'); }
    path.strip_prefix(parent).is_some_and(|tail| tail.starts_with('/'))
}

pub(super) struct Revision<'a> {
    registry: &'a Registry,
    path: String,
    version: u64,
}

impl Revision<'_> {
    pub fn current(&self) -> bool {
        self.registry.editors.lock().unwrap()[&self.path].0 == self.version
    }

    pub fn advance(&mut self) {
        self.version = self.version.wrapping_add(1);
    }
}

impl Drop for Revision<'_> {
    fn drop(&mut self) {
        let mut editors = self.registry.editors.lock().unwrap();
        let (_, count) = editors.get_mut(&self.path).unwrap();
        *count -= 1;
        if *count == 0 { editors.remove(&self.path); }
    }
}

impl Writing<'_> {
    pub fn changed(&self) {
        let mut editors = self.registry.editors.lock().unwrap();
        for (path, (version, _)) in editors.iter_mut() {
            if path == self.path.as_str() || self.tree && below(path, &self.path) {
                *version = version.wrapping_add(1);
            }
        }
    }
}

impl Registry {
    pub fn watch(&self, path: &str) -> Revision<'_> {
        let path = key(path);
        let mut editors = self.editors.lock().unwrap();
        let (version, count) = editors.entry(path.clone()).or_default();
        *count += 1;
        Revision { registry: self, path, version: *version }
    }

    pub fn reserve(&self, path: &str, tree: bool) -> Result<Writing<'_>, bool> {
        let path = Arc::new(key(path));
        let mut active = self.active.lock().unwrap();
        for (held, subtree) in active.iter() {
            if **held == *path || tree && below(held, &path) { return Err(false); }
            if *subtree && below(&path, held) { return Err(true); }
        }
        active.insert(path.clone(), tree);
        Ok(Writing { registry: self, path, tree })
    }

    pub fn action(&self, path: &str, tree: bool) -> Result<Writing<'_>, String> {
        self.reserve(path, tree).map_err(|_| format!("{path}: upload in progress"))
    }
}

#[cfg(test)]
#[path = "../test/sftp_writes.rs"]
mod tests;
