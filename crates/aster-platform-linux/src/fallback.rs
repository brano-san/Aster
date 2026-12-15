type Bucket = [Option<(char, bool, u16)>; 2];
const BUCKETS: usize = 8192;

#[derive(Default)]
pub(super) struct Cache {
    buckets: Vec<Bucket>,
    used: usize,
}

impl Cache {
    fn index(&self, c: char) -> usize {
        (u32::from(c).wrapping_mul(0x9e3779b9) >> (32 - self.buckets.len().ilog2())) as usize
    }

    pub fn get(&self, &(c, bold): &(char, bool)) -> Option<&u16> {
        if self.buckets.is_empty() { return None; }
        self.buckets[self.index(c)].iter().flatten().find(|&&(key, style, _)| (key, style) == (c, bold)).map(|entry| &entry.2)
    }

    pub fn insert(&mut self, (c, bold): (char, bool), face: u16) {
        if self.buckets.is_empty() {
            self.buckets.resize(64, [None; 2]);
        } else if self.buckets.len() < BUCKETS && self.used >= self.buckets.len() {
            let count = self.buckets.len() * 2;
            let previous = std::mem::replace(&mut self.buckets, vec![[None; 2]; count]);
            self.used = 0;
            for (key, style, id) in previous.into_iter().flatten().flatten() {
                self.insert((key, style), id);
            }
        }
        let index = self.index(c);
        let bucket = &mut self.buckets[index];
        if let Some(entry) = bucket.iter_mut().flatten().find(|entry| (entry.0, entry.1) == (c, bold)) {
            entry.2 = face;
            return;
        }
        self.used += usize::from(bucket[1].is_none());
        bucket[1] = bucket[0];
        bucket[0] = Some((c, bold, face));
    }

    pub fn clear(&mut self) {
        self.buckets.clear();
        self.used = 0;
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool { self.used == 0 }
}

pub(super) fn scan<T>(files: impl Iterator<Item = T>, covers: impl Fn(&T) -> bool, interrupted: impl Fn() -> bool) -> Vec<T> {
    let mut batch = Vec::new();
    for file in files {
        let found = covers(&file);
        batch.push(file);
        if found || batch.len().is_multiple_of(16) && interrupted() { break; }
    }
    batch
}

#[cfg(test)]
#[path = "../test/fallback.rs"]
mod tests;
