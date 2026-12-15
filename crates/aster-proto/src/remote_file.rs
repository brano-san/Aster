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
    if entries.len() < 2 { return; }
    let mut order: Vec<_> = entries.iter().enumerate().map(|(i, entry)| (i, entry.name.to_lowercase())).collect();
    order.sort_unstable_by(|(a, lower_a), (b, lower_b)| {
        entries[*b].dir.cmp(&entries[*a].dir)
            .then_with(|| lower_a.cmp(lower_b))
            .then_with(|| entries[*a].name.cmp(&entries[*b].name))
            .then_with(|| a.cmp(b))
    });
    for i in 0..order.len() {
        let mut current = i;
        while order[current].0 != i {
            let source = order[current].0;
            entries.swap(current, source);
            order[current].0 = current;
            current = source;
        }
        order[current].0 = current;
    }
}

#[cfg(test)]
#[path = "../test/remote_file.rs"]
mod tests;
