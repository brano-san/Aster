use aster_platform::Platform;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

type Answer = Arc<OnceLock<Option<String>>>;

#[derive(Default)]
struct Reads(Mutex<HashMap<u32, Answer>>);

impl Reads {
    fn read(&self, pid: u32, fresh: bool, probe: impl FnOnce(u32) -> Option<String>) -> Option<String> {
        let (answer, previous) = {
            let mut active = self.0.lock().unwrap();
            if !fresh {
                if let Some(answer) = active.get(&pid).cloned() {
                    drop(active);
                    return answer.wait().clone();
                }
            }
            let answer = Answer::default();
            let previous = active.insert(pid, answer.clone());
            (answer, previous)
        };
        if let Some(previous) = previous { previous.wait(); }
        let dir = probe(pid);
        let mut active = self.0.lock().unwrap();
        if active.get(&pid).is_some_and(|job| Arc::ptr_eq(&answer, job)) { active.remove(&pid); }
        let _ = answer.set(dir.clone());
        dir
    }
}

static READS: LazyLock<Reads> = LazyLock::new(Reads::default);

pub fn current<P: Platform>(pid: u32) -> Option<String> { READS.read(pid, false, P::process_cwd) }

pub fn fresh<P: Platform>(pid: u32) -> Option<String> { READS.read(pid, true, P::process_cwd) }

#[cfg(test)]
#[path = "../test/process_folder.rs"]
mod tests;
