use crate::WindowId;
use std::sync::Mutex;

#[derive(Default)]
pub struct Targets(Mutex<Batch>);

#[derive(Default)]
pub enum Batch {
    #[default]
    Empty,
    One(WindowId),
    Several(Vec<WindowId>),
    All,
}

impl Targets {
    pub fn request(&self, window: Option<WindowId>) -> bool {
        let mut batch = self.0.lock().unwrap();
        let post = matches!(*batch, Batch::Empty);
        match (&mut *batch, window) {
            (_, None) => *batch = Batch::All,
            (Batch::Empty, Some(id)) => *batch = Batch::One(id),
            (Batch::One(first), Some(id)) if *first != id => *batch = Batch::Several(vec![*first, id]),
            (Batch::Several(ids), Some(id)) if !ids.contains(&id) => ids.push(id),
            _ => {}
        }
        post
    }

    pub fn take(&self) -> Batch { std::mem::take(&mut *self.0.lock().unwrap()) }
}

impl Batch {
    pub fn dispatch<T>(self, nodes: impl IntoIterator<Item = T>, id: impl Fn(&T) -> WindowId, mut wake: impl FnMut(T)) {
        for node in nodes {
            let selected = match &self {
                Self::All => true,
                Self::Empty => false,
                Self::One(target) => *target == id(&node),
                Self::Several(targets) => targets.contains(&id(&node)),
            };
            if selected { wake(node); }
        }
    }
}

#[cfg(test)]
#[path = "../test/window_wake.rs"]
mod tests;
