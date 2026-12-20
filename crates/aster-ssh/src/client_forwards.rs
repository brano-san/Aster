use crate::client::{Conn, Tunnel};
use crate::forward::{self, Running};
use aster_proto::ssh_forward::{Command, Forward, ForwardStatus};
use std::sync::{Arc, Weak};
use tokio::sync::{mpsc, watch};

pub(super) struct LiveForwards {
    pub commands: mpsc::UnboundedSender<Command>,
    pub statuses: watch::Receiver<Vec<ForwardStatus>>,
}

struct Entry {
    status: ForwardStatus,
    listener: Option<Running>,
}

pub(super) struct ForwardWorker {
    commands: mpsc::UnboundedReceiver<Command>,
    statuses: watch::Sender<Vec<ForwardStatus>>,
    #[cfg(test)]
    pub(super) publications: usize,
    entries: Vec<Entry>,
    next_index: usize,
    pub(super) failure: mpsc::UnboundedSender<(usize, String)>,
    failed: mpsc::UnboundedReceiver<(usize, String)>,
}

impl ForwardWorker {
    pub fn new() -> (LiveForwards, Self) {
        let (send, commands) = mpsc::unbounded_channel();
        let (statuses, receive) = watch::channel(Vec::new());
        let (failure, failed) = mpsc::unbounded_channel();
        (LiveForwards { commands: send, statuses: receive }, Self {
            commands, statuses, failure, failed, entries: Vec::new(), next_index: 0,
            #[cfg(test)]
            publications: 0,
        })
    }

    pub async fn add(&mut self, conn: &Arc<Conn>, forward: Forward) -> ForwardStatus {
        let status = self.register(conn, forward).await;
        self.publish();
        status
    }

    pub(super) async fn register(&mut self, conn: &Arc<Conn>, forward: Forward) -> ForwardStatus {
        let index = self.next_index;
        let (bound, listener) = if let Forward::Remote { bind, port, host, host_port } = &forward {
            (conn.request_remote_forward(bind, *port, host, *host_port).await, None)
        } else {
            let failure = self.failure.clone();
            let opener = Arc::new(Tunnel(Arc::downgrade(conn)));
            match forward::listen(forward.clone(), opener, None, move |error| { let _ = failure.send((index, error)); }).await {
                Ok((listener, port)) => (Ok(u32::from(port)), Some(listener)),
                Err(error) => (Err(error), None),
            }
        };
        let status = ForwardStatus { index, forward, bound, stop_error: None };
        self.next_index += 1;
        self.entries.push(Entry { status: status.clone(), listener });
        status
    }

    async fn stop(&mut self, conn: &Conn, index: usize) {
        let Some(at) = self.entries.iter().position(|entry| entry.status.index == index) else { return };
        let entry = &mut self.entries[at];
        if let (Forward::Remote { bind, .. }, Ok(port)) = (&entry.status.forward, &entry.status.bound) {
            if let Err(error) = conn.cancel_remote_forward(bind, *port).await {
                entry.status.stop_error = Some(error);
                self.publish();
                return;
            }
        }
        if let Some(listener) = entry.listener.take() { listener.stop(); }
        self.entries.remove(at);
        self.publish();
    }

    pub(super) fn publish(&mut self) {
        #[cfg(test)]
        { self.publications += 1; }
        self.statuses.send_replace(self.entries.iter().map(|entry| entry.status.clone()).collect());
    }

    pub async fn run(mut self, conn: Weak<Conn>) {
        loop {
            let command = tokio::select! {
                command = self.commands.recv() => match command { Some(command) => command, None => break },
                Some((index, error)) = self.failed.recv() => {
                    if let Some(entry) = self.entries.iter_mut().find(|e| e.status.index == index) {
                        entry.listener.take();
                        entry.status.bound = Err(error);
                        self.publish();
                    }
                    continue;
                }
            };
            let Some(conn) = conn.upgrade() else { break };
            match command {
                Command::AddForward(forward) => { self.add(&conn, forward).await; }
                Command::StopForward(index) => self.stop(&conn, index).await,
            }
        }
    }
}
