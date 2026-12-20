use tokio_util::sync::CancellationToken;
use crate::sftp::{ReadClient, Reply};
use crossbeam_channel::Sender;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::oneshot;

const MAX_PENDING: usize = 8;

struct Pending {
    path: PathBuf,
    claim: oneshot::Sender<()>,
}

#[derive(Default)]
struct State {
    enabled: bool,
    closed: bool,
    pending: HashMap<u64, Option<Pending>>,
}

#[derive(Default)]
pub(crate) struct Edits(Mutex<State>);

pub(super) struct Slot<'a> {
    edits: &'a Edits,
    id: u64,
    enabled: bool,
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if self.enabled { self.edits.revoke(self.id); }
    }
}

impl ReadClient {
    pub fn require_edit_claims(&self) {
        self.0.edits.0.lock().unwrap().enabled = true;
    }

    pub fn claim_edit(&self, id: u64, local: &Path) -> bool {
        self.0.edits.take(id, local).is_some_and(|p| p.claim.send(()).is_ok())
    }

    pub fn reject_edit(&self, id: u64, local: &Path) -> bool {
        self.0.edits.take(id, local).is_some()
    }
}

impl Edits {
    fn take(&self, id: u64, local: &Path) -> Option<Pending> {
        let mut state = self.0.lock().unwrap();
        if state.pending.get(&id)?.as_ref()?.path != local { return None; }
        state.pending.remove(&id)?
    }

    pub fn close(&self) {
        let mut state = self.0.lock().unwrap();
        if state.enabled {
            state.closed = true;
            state.pending.clear();
        }
    }

    pub fn revoke(&self, id: u64) {
        self.0.lock().unwrap().pending.remove(&id);
    }

    pub fn reserve(&self, id: u64, cancel: &CancellationToken) -> Result<Slot<'_>, String> {
        let mut state = self.0.lock().unwrap();
        if state.closed || cancel.is_cancelled() { return Err("cancelled".into()); }
        if state.enabled {
            if state.pending.len() >= MAX_PENDING || state.pending.contains_key(&id) { return Err("transfer queue limit exceeded".into()); }
            state.pending.insert(id, None);
        }
        Ok(Slot { edits: self, id, enabled: state.enabled })
    }
}

impl Slot<'_> {
    pub async fn hand_over(self, replies: &Sender<Reply>, local: &Path, cancel: &CancellationToken, timeout: Duration) -> Result<(), String> {
        let id = self.id;
        let mut receive = {
            let mut state = self.edits.0.lock().unwrap();
            if state.closed || cancel.is_cancelled() { return Err("cancelled".into()); }
            if self.enabled {
                let (claim, rx) = oneshot::channel();
                *state.pending.get_mut(&id).ok_or("cancelled")? = Some(Pending { path: local.into(), claim });
                Some(rx)
            } else { None }
        };
        replies.send(Reply::Editing { id, local: local.into() }).map_err(|_| "cancelled")?;
        let Some(rx) = &mut receive else { return Ok(()) };
        tokio::select! {
            result = &mut *rx => return result.map_err(|_| "cancelled".into()),
            _ = cancel.cancelled() => (),
            _ = tokio::time::sleep(timeout) => (),
        };
        self.edits.revoke(id);
        rx.close();
        if rx.try_recv().is_ok() { Ok(()) } else { Err("cancelled".into()) }
    }
}

pub(super) async fn discard(local: &Path) {
    if let Err(error) = tokio::fs::remove_file(local).await {
        if error.kind() != std::io::ErrorKind::NotFound { tracing::warn!("could not remove unclaimed edit: {error}"); }
    }
}

#[cfg(test)]
#[path = "../test/sftp_edits.rs"]
mod tests;
