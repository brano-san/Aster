use crate::client::{Conn, Tunnel};
use crate::forward::{self, Event, Running};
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
    monitor: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        if let Some(task) = self.monitor.take() { task.abort(); }
    }
}

pub(super) struct ForwardWorker {
    commands: mpsc::UnboundedReceiver<Command>,
    statuses: watch::Sender<Vec<ForwardStatus>>,
    entries: Vec<Entry>,
    next_index: usize,
    failure: mpsc::UnboundedSender<(usize, String)>,
    failed: mpsc::UnboundedReceiver<(usize, String)>,
}

impl ForwardWorker {
    pub fn new() -> (LiveForwards, Self) {
        let (send, commands) = mpsc::unbounded_channel();
        let (statuses, receive) = watch::channel(Vec::new());
        let (failure, failed) = mpsc::unbounded_channel();
        (LiveForwards { commands: send, statuses: receive }, Self { commands, statuses, failure, failed, entries: Vec::new(), next_index: 0 })
    }

    pub async fn add(&mut self, conn: &Arc<Conn>, forward: Forward) -> ForwardStatus {
        let (events, seen) = mpsc::unbounded_channel();
        self.start(conn, forward, events, seen).await
    }

    pub(super) async fn start(&mut self, conn: &Arc<Conn>, forward: Forward, events: mpsc::UnboundedSender<Event>, mut seen: mpsc::UnboundedReceiver<Event>) -> ForwardStatus {
        let (bound, listener) = if let Forward::Remote { bind, port, host, host_port } = &forward {
            (conn.request_remote_forward(bind, *port, host, *host_port).await, None)
        } else {
            let listener = forward::start(forward.clone(), Arc::new(Tunnel(Arc::downgrade(conn))), events).await;
            match seen.try_recv() {
                Ok(Event::Listening { port, .. }) => (Ok(u32::from(port)), Some(listener)),
                Ok(Event::Failed { error, .. }) => (Err(error), None),
                _ => (Err("the listener did not report its bind result".into()), None),
            }
        };
        let status = ForwardStatus { index: self.next_index, forward, bound, stop_error: None };
        self.next_index += 1;
        let monitor = listener.as_ref().map(|_| {
            let failure = self.failure.clone();
            let index = status.index;
            tokio::spawn(async move {
                while let Some(event) = seen.recv().await {
                    if let Event::Failed { error, .. } = event {
                        let _ = failure.send((index, error));
                        break;
                    }
                }
            })
        });
        self.entries.push(Entry { status: status.clone(), listener, monitor });
        self.publish();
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

    fn publish(&self) {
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
