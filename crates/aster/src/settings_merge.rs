use aster_core::config::Config;
use std::collections::BTreeSet;

pub fn align(base: &Config, local: &mut Config, disk: &mut Config) {
    insertions(&base.profiles, &mut local.profiles, &mut disk.profiles, |p| &p.id);
    insertions(&base.groups, &mut local.groups, &mut disk.groups, |g| &g.id);
    insertions(&base.color_schemes, &mut local.color_schemes, &mut disk.color_schemes, |s| &s.name);
}

fn insertions<T: Clone>(base: &[T], local: &mut Vec<T>, disk: &mut Vec<T>, key: fn(&T) -> &str) {
    if local.len() <= base.len() || disk.len() <= base.len() { return; }
    let anchors: BTreeSet<_> = base.iter().map(key).collect();
    if anchors.len() != base.len() || anchors.contains("") { return; }
    for items in [&*local, &*disk] {
        if !items.iter().map(key).filter(|id| anchors.contains(id)).eq(base.iter().map(key)) { return; }
    }
    let mut left = local.iter().peekable();
    let mut right = disk.iter().peekable();
    let mut mine = Vec::new();
    let mut theirs = Vec::new();
    let mut seen = BTreeSet::new();
    loop {
        let (a, b) = match (left.peek(), right.peek()) {
            (Some(a), Some(b)) if key(a) == key(b) => (left.next().unwrap(), right.next().unwrap()),
            (None, None) => break,
            (a, b) => {
                let item = match (a, b) {
                    (Some(x), Some(y)) if anchors.contains(key(x)) || (!anchors.contains(key(y)) && key(x) > key(y)) => right.next().unwrap(),
                    (None, _) => right.next().unwrap(),
                    _ => left.next().unwrap(),
                };
                (item, item)
            }
        };
        if key(a).is_empty() || !seen.insert(key(a)) { return; }
        mine.push(a.clone());
        theirs.push(b.clone());
    }
    *local = mine;
    *disk = theirs;
}
