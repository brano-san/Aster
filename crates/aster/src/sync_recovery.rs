use super::{conflict_copy, machine_name, seconds, sync, Issue, Store};
use std::fs;
use std::path::Path;
use std::time::SystemTime;

enum Action {
    Write,
    Conflict,
    Delete,
}

fn action(previous: Option<&str>, local: Option<&str>, remote: Option<&str>) -> Option<Action> {
    if remote == local { return None; }
    match (local, remote == previous) {
        (Some(_), true) => Some(Action::Write),
        (Some(_), false) => Some(Action::Conflict),
        (None, true) => Some(Action::Delete),
        (None, false) => None,
    }
}

pub(super) fn apply(store: &Store, staging: &Path, changes: &[u8], ancestor: Option<&str>, local: &str,
    mut read: impl FnMut(&str, &str) -> Result<String, Issue>) -> Result<Vec<String>, Issue> {
    fs::create_dir(staging)?;
    let changes = std::str::from_utf8(changes).map_err(|_| Issue::Git("diff"))?;
    let mut fields = changes.split_terminator('\0');
    let mut plan = Vec::new();
    while let Some(field) = fields.next() {
        let (status, file) = if ancestor.is_some() {
            (field, fields.next().ok_or(Issue::Git("diff"))?)
        } else {
            ("A", field)
        };
        if !matches!(status, "A" | "M" | "D") || file.is_empty() { return Err(Issue::Git("diff")); }
        let Some(name) = file.strip_prefix("aster-sync/").and_then(|file| file.strip_suffix(".toml")).filter(|name| sync::valid_name(name)) else { continue };
        let previous = ancestor.filter(|_| status != "A").map(|revision| read(revision, file)).transpose()?;
        let current = if status == "D" { None } else { Some(read(local, file)?) };
        let remote = store.read(name)?;
        if let Some(action) = action(previous.as_deref(), current.as_deref(), remote.as_deref()) {
            let path = staging.join(plan.len().to_string());
            if let Some(text) = current { fs::write(&path, text)?; }
            plan.push((name, action, path));
        }
    }
    let mut conflicts = Vec::new();
    for (name, action, path) in plan {
        if matches!(action, Action::Delete) {
            store.delete(name, &machine_name())?;
            continue;
        }
        let text = fs::read_to_string(&path)?;
        let machine = sync::metadata(&text).map_or_else(|_| machine_name(), |meta| meta.machine);
        if matches!(action, Action::Conflict) {
            conflicts.push(conflict_copy(store, name, &text, &machine, seconds(SystemTime::now()))?);
        } else {
            store.write(name, &text, false, &machine)?;
        }
        fs::remove_file(path)?;
    }
    fs::remove_dir(staging)?;
    Ok(conflicts)
}

#[cfg(test)]
#[path = "../test/sync_recovery.rs"]
mod tests;
