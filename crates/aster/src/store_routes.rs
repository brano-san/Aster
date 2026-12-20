use aster_core::notifications::{Notification, Target};
use aster_platform::WindowId;
use std::collections::HashMap;
use std::sync::{Arc, Weak, atomic::{AtomicBool, Ordering}};

#[derive(Default)]
pub struct Notifications(HashMap<(u64, u64), Weak<AtomicBool>>);

impl Notifications {
    pub fn register(&mut self, note: &Notification) {
        if let (Target::Program { pane, ticket }, Some(flag)) = (note.target, &note.withdrawn) {
            self.0.retain(|_, live| live.upgrade().is_some_and(|flag| !flag.load(Ordering::Acquire)));
            self.0.insert((pane, ticket), Arc::downgrade(flag));
        }
    }

    pub fn resolve(&mut self, original: WindowId, target: Target, consume: bool, owner: impl FnOnce(u64) -> Option<WindowId>,
                   tab_owner: impl FnOnce(u64) -> Option<WindowId>) -> Option<WindowId> {
        if let Target::Tab(key) = target { return Some(tab_owner(key).unwrap_or(original)); }
        let Target::Program { pane, ticket } = target else { return Some(original) };
        let key = (pane, ticket);
        let flag = if consume { self.0.remove(&key)? } else { self.0.get(&key)?.clone() };
        if flag.upgrade()?.load(Ordering::Acquire) { return None; }
        owner(pane)
    }

    pub fn forget(&mut self, pane: u64) {
        self.0.retain(|&(id, _), _| id != pane);
    }
}

#[cfg(test)]
#[path = "../test/store_routes.rs"]
mod tests;
