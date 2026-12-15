use crate::WindowId;
use std::collections::HashSet;
use std::sync::Mutex;

#[derive(Default)]
pub struct Targets(Mutex<Pending>);

#[derive(Default)]
pub struct Pending {
    normal: Batch,
    effects: Batch,
}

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
        let post = batch.empty();
        if let Some(id) = window { batch.normal.insert(id); } else { batch.normal = Batch::All; }
        post
    }

    pub fn effects(&self, window: WindowId) -> bool {
        let mut batch = self.0.lock().unwrap();
        let post = batch.empty();
        batch.effects.insert(window);
        post
    }

    pub fn take(&self) -> Pending { std::mem::take(&mut *self.0.lock().unwrap()) }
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

    fn contains(&self, id: WindowId) -> bool {
        match self {
            Self::All => true,
            Self::Empty => false,
            Self::One(target) => *target == id,
            Self::Nearby { base, bits } => id.checked_sub(*base).is_some_and(|offset| offset < 64 && bits & (1 << offset) != 0),
            Self::Several(targets) => targets.contains(&id),
        }
    }
}

impl Pending {
    fn empty(&self) -> bool { matches!(self.normal, Batch::Empty) && matches!(self.effects, Batch::Empty) }

    pub fn dispatch<T>(self, nodes: impl IntoIterator<Item = T>, id: impl Fn(&T) -> WindowId, mut wake: impl FnMut(T)) {
        self.dispatch_with(nodes, id, |node, _| wake(node));
    }

    pub fn dispatch_with<T>(self, nodes: impl IntoIterator<Item = T>, id: impl Fn(&T) -> WindowId, mut wake: impl FnMut(T, bool)) {
        for node in nodes {
            let window = id(&node);
            let full = self.normal.contains(window);
            if full || self.effects.contains(window) { wake(node, full); }
        }
    }
}

#[cfg(test)]
#[path = "../test/window_wake.rs"]
mod tests;
