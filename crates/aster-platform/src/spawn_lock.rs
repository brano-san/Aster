use std::process::{Child, Command};
use std::sync::{PoisonError, RwLock};

static LOCK: RwLock<()> = RwLock::new(());

pub fn spawn(command: &mut Command) -> std::io::Result<Child> {
    shared(|| command.spawn())
}

pub fn shared<T>(run: impl FnOnce() -> T) -> T {
    let _guard = LOCK.read().unwrap_or_else(PoisonError::into_inner);
    run()
}

pub fn exclusive<T>(run: impl FnOnce() -> T) -> T {
    let _guard = LOCK.write().unwrap_or_else(PoisonError::into_inner);
    run()
}

#[cfg(test)]
#[path = "../test/spawn_lock.rs"]
mod tests;
