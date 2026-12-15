use crate::files::{date, human_size, permissions, FileEntry};

#[derive(PartialEq)]
struct Attributes {
    mode: Option<u32>,
    size: Option<u64>,
    modified: Option<u64>,
    language: &'static str,
}

struct Row {
    key: Attributes,
    columns: [Option<String>; 3],
}

#[derive(Default)]
pub(crate) struct Labels(Vec<Row>);

impl Labels {
    pub fn truncate(&mut self, visible: usize) {
        self.0.truncate(visible);
    }

    pub fn row(&mut self, slot: usize, entry: &FileEntry) -> &[Option<String>; 3] {
        let key = Attributes { mode: entry.mode, size: (!entry.dir).then_some(entry.size), modified: entry.modified, language: crate::i18n::language() };
        if self.0.get(slot).is_none_or(|old| old.key != key) {
            let columns = [key.mode.map(permissions), key.size.map(human_size), key.modified.map(date)];
            let row = Row { key, columns };
            if slot == self.0.len() { self.0.push(row); } else { self.0[slot] = row; }
        }
        &self.0[slot].columns
    }
}

#[cfg(test)]
#[path = "../test/file_labels.rs"]
mod tests;
