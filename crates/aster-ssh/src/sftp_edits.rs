use crate::sftp::{cancelled, ReadClient, Reply};
use crossbeam_channel::Sender;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tokio::sync::{oneshot, Notify};

struct Pending {
    path: PathBuf,
    claim: oneshot::Sender<()>,
}

#[derive(Default)]
pub(crate) struct Edits(Mutex<Option<HashMap<u64, Pending>>>);

impl ReadClient {
    pub fn require_edit_claims(&self) {
        self.0.edits.0.lock().unwrap().get_or_insert_with(HashMap::new);
    }

    pub fn claim_edit(&self, id: u64, local: &Path) -> bool {
        let mut state = self.0.edits.0.lock().unwrap();
        let Some(pending) = state.as_mut() else { return false };
        if pending.get(&id).is_none_or(|entry| entry.path != local) { return false; }
        pending.remove(&id).unwrap().claim.send(()).is_ok()
    }
}

impl Edits {
    pub async fn hand_over(&self, replies: &Sender<Reply>, id: u64, local: &Path, cancel: &Notify) -> Result<(), String> {
        if cancelled(cancel) { return Err("cancelled".into()); }
        let claim = self.0.lock().unwrap().as_mut().map(|pending| {
            let (claim, rx) = oneshot::channel();
            pending.insert(id, Pending { path: local.into(), claim });
            rx
        });
        let sent = replies.send(Reply::Editing { id, local: local.into() }).is_ok();
        let accepted = match claim {
            None => sent,
            Some(mut rx) => {
                let accepted = sent && tokio::select! {
                    biased;
                    result = &mut rx => result.is_ok(),
                    _ = cancel.notified() => {
                        cancel.notify_one();
                        rx.close();
                        rx.try_recv().is_ok()
                    }
                };
                self.0.lock().unwrap().as_mut().unwrap().remove(&id);
                accepted
            }
        };
        if accepted { Ok(()) } else { Err("cancelled".into()) }
    }
}

pub(super) async fn discard(local: &Path) {
    if let Err(error) = tokio::fs::remove_file(local).await {
        if error.kind() != std::io::ErrorKind::NotFound { tracing::warn!("could not remove unclaimed edit: {error}"); }
    }
    if let Some(parent) = local.parent() { let _ = tokio::fs::remove_dir(parent).await; }
}
