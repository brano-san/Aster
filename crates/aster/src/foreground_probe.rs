use aster_platform::WindowId;
use crossbeam_channel::{bounded, Sender};

pub type Child = Option<(u32, String)>;
type Requests = Vec<(u64, u32)>;
pub type Answers = Vec<(u64, u32, Child)>;

#[derive(Default)]
pub struct Probe {
    queue: Option<Sender<(WindowId, Requests)>>,
    pending: Requests,
}

impl Probe {
    pub fn push(&mut self, request: u64, pid: u32) { self.pending.push((request, pid)); }

    pub fn flush<F: Fn(WindowId, Answers) + Send + 'static>(&mut self, window: WindowId, lookup: fn(&[u32]) -> Vec<Child>, post: impl FnOnce() -> F) -> Result<(), Requests> {
        if self.pending.is_empty() { return Ok(()); }
        let batch = std::mem::take(&mut self.pending);
        if self.queue.is_none() {
            let (tx, rx) = bounded::<(WindowId, Requests)>(32);
            let post = post();
            let worker = std::thread::Builder::new().name("aster-foreground-child".into()).spawn(move || {
                for (id, requests) in rx {
                    let pids: Vec<_> = requests.iter().map(|&(_, pid)| pid).collect();
                    post(id, answers(requests, lookup(&pids)));
                }
            });
            if let Err(error) = worker {
                tracing::warn!(%error, "foreground child lookup failed");
                return Err(batch);
            }
            self.queue = Some(tx);
        }
        self.queue.as_ref().unwrap().try_send((window, batch)).map_err(|error| {
            if error.is_disconnected() { self.queue = None; }
            error.into_inner().1
        })
    }
}

fn answers(requests: Requests, children: Vec<Child>) -> Answers {
    let mut children = children.into_iter();
    requests.into_iter().map(|(request, pid)| (request, pid, children.next().flatten())).collect()
}

#[cfg(test)]
#[path = "../test/foreground_probe.rs"]
mod tests;
