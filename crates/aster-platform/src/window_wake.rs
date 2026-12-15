use crate::WindowId;
use std::collections::HashSet;
use std::sync::Mutex;

#[derive(Default)]
pub struct Targets(Mutex<Batch>);

#[derive(Default)]
pub enum Batch {
    #[default]
    Empty,
    One(WindowId),
    Nearby { base: WindowId, bits: u64 },
    Several(Box<HashSet<WindowId>>),
    All,
}

impl Targets {
    pub fn request(&self, window: Option<WindowId>) -> bool {
        let mut batch = self.0.lock().unwrap();
        let post = matches!(*batch, Batch::Empty);
        if let Some(id) = window { batch.insert(id); } else { *batch = Batch::All; }
        post
    }

    pub fn take(&self) -> Batch { std::mem::take(&mut *self.0.lock().unwrap()) }
}

impl Batch {
    fn insert(&mut self, id: WindowId) {
        match self {
            Self::Empty => *self = Self::One(id),
            Self::One(first) if *first != id => {
                let base = id.min(*first);
                let distance = first.abs_diff(id);
                *self = if distance < 64 { Self::Nearby { base, bits: 1 | (1 << distance) } }
                    else { Self::Several(Box::new(HashSet::from([*first, id]))) };
            }
            Self::Nearby { base, bits } => {
                let shift = base.saturating_sub(id);
                if shift <= u64::from(bits.leading_zeros()) && id.saturating_sub(*base) < 64 {
                    *base -= shift;
                    *bits = (*bits << shift) | (1 << (id - *base));
                } else {
                    let mut ids = HashSet::with_capacity(bits.count_ones() as usize + 1);
                    while *bits != 0 {
                        ids.insert(*base + u64::from(bits.trailing_zeros()));
                        *bits &= *bits - 1;
                    }
                    ids.insert(id);
                    *self = Self::Several(Box::new(ids));
                }
            }
            Self::Several(ids) => { ids.insert(id); }
            _ => {}
        }
    }

    pub fn dispatch<T>(self, nodes: impl IntoIterator<Item = T>, id: impl Fn(&T) -> WindowId, mut wake: impl FnMut(T)) {
        for node in nodes {
            let selected = match &self {
                Self::All => true,
                Self::Empty => false,
                Self::One(target) => *target == id(&node),
                Self::Nearby { base, bits } => id(&node).checked_sub(*base).is_some_and(|offset| offset < 64 && bits & (1 << offset) != 0),
                Self::Several(targets) => targets.contains(&id(&node)),
            };
            if selected { wake(node); }
        }
    }
}

#[cfg(test)]
#[path = "../test/window_wake.rs"]
mod tests;
