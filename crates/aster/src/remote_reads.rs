use aster_core::files::{FileReply, FileRequest};
use aster_core::app::Effect;
use aster_ssh::{console::Input, sftp};
use crossbeam_channel::{Receiver, Sender};
use std::path::{Path, PathBuf};
use tokio::sync::mpsc::UnboundedSender;
use crate::edit_open::Failure;
use crate::remote::{MAX_DELIVERIES, Update};

pub struct Control {
    pub input: UnboundedSender<Input>,
    client: sftp::ReadClient,
    tickets: Sender<Ticket>,
    next: u64,
    preview: Option<u64>,
}

pub struct Ticket {
    id: u64,
    result: Receiver<sftp::ReadReply>,
    failure: FileReply,
}

pub struct Answer {
    reply: FileReply,
    failure: FileReply,
    lease: sftp::ReadLease,
}

impl Answer {
    pub fn take(self) -> (FileReply, Option<sftp::ReadLease>) {
        (if self.lease.is_current() { self.reply } else { self.failure }, Some(self.lease))
    }
}

fn prepare(request: &mut sftp::Request, next: &mut u64) -> Option<u64> {
    match request {
        sftp::Request::List { id, .. } | sftp::Request::OpenLink { id, .. } => Some(*id),
        sftp::Request::View { preview, target, .. } => {
            if *preview { *target = None; }
            *next = next.wrapping_add(1);
            Some(*next)
        }
        _ => None,
    }
}

impl Control {
    pub fn new(input: UnboundedSender<Input>, client: sftp::ReadClient) -> (Self, Receiver<Ticket>) {
        client.require_edit_claims();
        let (tickets, rx) = crossbeam_channel::bounded(MAX_DELIVERIES);
        (Self { input, client, tickets, next: 0, preview: None }, rx)
    }

    pub fn submit(&mut self, request: FileRequest, downloads: &Path, failure: &FileReply) -> bool {
        let mut request = crate::remote::file_request(request, downloads);
        let Some(id) = prepare(&mut request, &mut self.next) else {
            return self.input.send(Input::Sftp(request)).is_ok();
        };
        if self.tickets.is_full() { return false; }
        let preview = matches!(request, sftp::Request::View { preview: true, .. });
        let Ok(result) = self.client.submit(id, request) else { return false };
        if preview { self.preview = Some(id); }
        self.tickets.try_send(Ticket { id, result, failure: failure.clone() }).is_ok()
    }

    pub fn cancel_preview(&mut self) {
        if let Some(id) = self.preview.take() { self.client.cancel_preview(id); }
    }

    pub fn hand_over<P: aster_platform::Platform>(&self, id: u64, local: PathBuf, editor: &str, effects: &mut Vec<Effect>, report: impl FnOnce(Result<(), Failure>) + Send + 'static) {
        let accepted = take_open(effects, &local, |accept| {
            if accept { self.client.claim_edit(id, &local) }
            else { self.client.reject_edit(id, &local); false }
        });
        if accepted {
            let input = self.input.clone();
            let started = std::time::SystemTime::now();
            crate::edit_open::open::<P>(local.clone(), editor.to_owned(), move |result| {
                if matches!(result, Err(Failure::Refused | Failure::Launch(_))) {
                    let _ = input.send(Input::Sftp(sftp::Request::Cancel { id }));
                    if let Err(error) = std::thread::Builder::new().name("aster-edit-cleanup".into()).spawn(move || discard_unopened(&local, started)) {
                        tracing::warn!("edit cleanup: {error}");
                    }
                }
                report(result);
            });
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) { self.cancel_preview(); }
}

fn take_open(effects: &mut Vec<Effect>, local: &Path, decide: impl FnOnce(bool) -> bool) -> bool {
    let path = local.to_string_lossy();
    let index = effects.iter().position(|effect| matches!(effect, Effect::Open(target) if *target == path));
    let accepted = decide(index.is_some() && local.to_str().is_some());
    if let Some(index) = index { effects.remove(index); }
    accepted
}

fn discard_unopened(path: &Path, started: std::time::SystemTime) {
    if std::fs::symlink_metadata(path).is_ok_and(|info| info.is_file() && info.modified().is_ok_and(|time| time <= started)) {
        if let Err(error) = std::fs::remove_file(path) { tracing::warn!("edit cleanup: {error}"); }
        else if let Some(dir) = path.parent() { let _ = std::fs::remove_dir(dir); }
    }
}

fn decode(id: u64, expected: u64, current: bool, failure: &FileReply, read: impl FnOnce() -> FileReply) -> Option<FileReply> {
    if id != expected || !current { return None; }
    let mut reply = read();
    if let (FileReply::Viewed { target, .. }, FileReply::Viewed { target: original, .. }) = (&mut reply, failure) {
        *target = *original;
    }
    Some(reply)
}

impl Ticket {
    fn finish(self, result: Result<sftp::ReadReply, crossbeam_channel::RecvError>) -> Update {
        if let Ok(sftp::ReadReply { id, reply, lease }) = result {
            if let Some(reply) = decode(id, self.id, lease.is_current(), &self.failure, || crate::remote::file_reply(reply)) {
                return Update::Read(Box::new(Answer { reply, failure: self.failure, lease }));
            }
        }
        Update::File(self.failure)
    }
}

pub enum Incoming {
    File(Result<sftp::Reply, crossbeam_channel::RecvError>),
    Event(Result<aster_ssh::console::SshEvent, crossbeam_channel::RecvError>),
    Exit(Result<crate::session::Exit, crossbeam_channel::RecvError>),
    Read(Update),
    Pending,
}

pub struct Reads {
    tickets: Receiver<Ticket>,
    waiting: Vec<Ticket>,
}

impl Reads {
    pub fn new(tickets: Receiver<Ticket>) -> Self { Self { tickets, waiting: Vec::new() } }

    pub fn next(&mut self, files: &Receiver<sftp::Reply>, events: &Receiver<aster_ssh::console::SshEvent>, exits: &Receiver<crate::session::Exit>) -> Incoming {
        let mut select = crossbeam_channel::Select::new();
        select.recv(files);
        select.recv(events);
        select.recv(exits);
        for ticket in &self.waiting { select.recv(&ticket.result); }
        if self.waiting.len() < MAX_DELIVERIES { select.recv(&self.tickets); }
        let operation = select.select();
        match operation.index() {
            0 => Incoming::File(operation.recv(files)),
            1 => Incoming::Event(operation.recv(events)),
            2 => Incoming::Exit(operation.recv(exits)),
            index if index == 3 + self.waiting.len() => {
                match operation.recv(&self.tickets) {
                    Ok(ticket) => self.waiting.push(ticket),
                    Err(_) => self.tickets = crossbeam_channel::never(),
                }
                Incoming::Pending
            }
            index => {
                let index = index - 3;
                let result = operation.recv(&self.waiting[index].result);
                Incoming::Read(self.waiting.swap_remove(index).finish(result))
            }
        }
    }
}

#[cfg(test)]
pub(crate) use tests::cancelled;
#[cfg(test)]
#[path = "../test/remote_reads.rs"]
mod tests;
