use aster_platform::{Pty, Spawned};
use aster_ssh::client::{self, Request};
use aster_core::files::{FileReply, FileRequest};
use aster_ssh::console::Input;
use aster_ssh::secrets::Secrets;
use aster_ssh::sftp;
use std::sync::Arc;
use crossbeam_channel::Receiver;
use std::io::{self, Write};
use crate::session_output::Output;
use std::path::PathBuf;
use tokio::sync::mpsc::UnboundedSender;

struct Keys(UnboundedSender<Input>);

impl Write for Keys {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.send(Input::Data(buf.to_vec())).map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Channel {
    input: UnboundedSender<Input>,
    shell_open: Arc<std::sync::atomic::AtomicBool>,
}

impl Pty for Channel {
    fn typed(&self, login: &Arc<aster_platform::LoginGate>) {
        if self.shell_open.load(std::sync::atomic::Ordering::Acquire) { return login.complete(); }
        let login = login.clone();
        let _ = self.input.send(Input::Typed(aster_ssh::console::Typed::new(move || login.complete())));
    }

    fn key_sender(&self) -> Option<aster_platform::KeySender> {
        let input = self.input.clone();
        Some(Box::new(move |bytes| input.send(Input::Data(bytes)).map_err(|_| io::ErrorKind::BrokenPipe.into())))
    }

    fn transfer_writer(&self) -> Option<aster_platform::TransferWriter> {
        let input = self.input.clone();
        Some(std::sync::Arc::new(move |bytes, receipt| input.send(Input::Transfer(bytes, receipt)).map_err(|_| io::ErrorKind::BrokenPipe.into())))
    }

    fn resize(&self, cols: u16, rows: u16) {
        let _ = self.input.send(Input::Resize(cols, rows));
    }

    fn kill(&self) {
        let _ = self.input.send(Input::Close);
    }

    fn pid(&self) -> u32 {
        0
    }
}

pub const MAX_DELIVERIES: usize = 32;

type Progress = std::sync::Mutex<Option<FileReply>>;

pub enum Delivery {
    Direct(Update),
    Progress(Arc<Progress>),
}

impl Delivery {
    pub fn take(self) -> Update {
        match self {
            Self::Direct(update) => update,
            Self::Progress(cell) => Update::File(cell.lock().unwrap().take().expect("pending progress")),
        }
    }
}

#[derive(Default)]
pub struct Pending {
    progress: std::collections::HashMap<u64, std::sync::Weak<Progress>>,
}

impl Pending {
    pub fn enqueue(&mut self, update: Update) -> Option<Delivery> {
        let Update::File(reply @ FileReply::Progress { id, .. }) = update else {
            self.progress.clear();
            return Some(Delivery::Direct(update));
        };
        if let Some(cell) = self.progress.get(&id).and_then(std::sync::Weak::upgrade) {
            let mut slot = cell.lock().unwrap();
            if slot.is_some() {
                *slot = Some(reply);
                return None;
            }
        }
        if self.progress.len() >= MAX_DELIVERIES {
            self.progress.retain(|_, slot| slot.strong_count() > 0);
        }
        let cell = Arc::new(std::sync::Mutex::new(Some(reply)));
        self.progress.insert(id, Arc::downgrade(&cell));
        Some(Delivery::Progress(cell))
    }
}

pub enum Update {
    File(FileReply),
    Read(Box<crate::remote_reads::Answer>),
    Event(aster_ssh::console::SshEvent),
    Exit(crate::session::Exit),
}

pub fn prepare(stream: Option<&aster_core::profile::Stream>, pane: u64) -> io::Result<(crate::stream::Prepared, crate::worker::Worker)> {
    Ok((crate::stream::Prepared::new(stream)?, crate::worker::Worker::prepare(format!("aster-files-{pane}"))?))
}

pub fn forward(mut files: Receiver<sftp::Reply>, mut events: Receiver<aster_ssh::console::SshEvent>, exits: Receiver<crate::session::Exit>, tickets: Receiver<crate::remote_reads::Ticket>, mut send: impl FnMut(Update) -> bool) {
    use crate::remote_reads::{Incoming, Reads};
    let mut reads = Reads::new(tickets);
    loop {
        match reads.next(&files, &events, &exits) {
            Incoming::Pending => (),
            Incoming::Read(update) => if !send(update) { return; },
            Incoming::File(reply) => match reply {
                Ok(reply) => if !send(Update::File(file_reply(reply))) { return; },
                Err(_) => files = crossbeam_channel::never(),
            },
            Incoming::Event(event) => match event {
                Ok(event) => if !send(Update::Event(event)) { return; },
                Err(_) => events = crossbeam_channel::never(),
            },
            Incoming::Exit(exit) => {
                let Ok(exit) = exit else { return };
                for reply in files.try_iter().take(files.len()) {
                    if !send(Update::File(file_reply(reply))) { return; }
                }
                for event in events.try_iter().take(events.len()) {
                    if !send(Update::Event(event)) { return; }
                }
                send(Update::Exit(exit));
                return;
            }
        }
    }
}

pub struct Remote {
    pub spawned: Spawned,
    pub control: crate::remote_reads::Control,
    pub tickets: Receiver<crate::remote_reads::Ticket>,
    pub files: Receiver<sftp::Reply>,
    pub events: Receiver<aster_ssh::console::SshEvent>,
}

pub fn reply_window(
    session: aster_platform::WindowId,
    current: Option<&UnboundedSender<Input>>,
    source: &UnboundedSender<Input>,
    reply: &FileReply,
    owner: impl FnOnce(aster_core::panes::PaneId) -> Option<aster_platform::WindowId>,
) -> Option<aster_platform::WindowId> {
    if !current?.same_channel(source) { return None; }
    match reply {
        FileReply::Viewed { target: Some(pane), .. } => owner(*pane),
        _ => Some(session),
    }
}

pub fn file_reply(reply: sftp::Reply) -> FileReply {
    match reply {
        sftp::Reply::Listing { id, path, entries } => FileReply::Listing { id, path, entries },
        sftp::Reply::LinkFile { id, path } => FileReply::LinkFile { id, path },
        sftp::Reply::NavigationFailed { id, error } => FileReply::NavigationFailed { id, error: aster_core::i18n::ssh_error(&error) },
        sftp::Reply::Progress { id, done, total } => FileReply::Progress { id, done, total },
        sftp::Reply::Viewed { remote, preview, target, result } => {
            let decode = if preview { crate::file_viewer::preview } else { crate::file_viewer::decode };
            use aster_core::file_viewer::FileError;
            let result = result.map_err(|e| match e {
                sftp::ViewError::RegularFile => FileError::RegularFile,
                sftp::ViewError::Limit(kib) => FileError::RemoteLimit(kib),
                sftp::ViewError::Remote(error) => FileError::Io(aster_core::i18n::ssh_error(&error)),
            }).and_then(|bytes| decode(std::path::Path::new(&remote), bytes)).map_err(|e| e.message());
            FileReply::Viewed { remote, result, target }
        }
        sftp::Reply::Collision { id, local, replaceable } => FileReply::Collision { id, path: local.display().to_string(), replaceable },
        sftp::Reply::UploadCollision { id, remote, replaceable } => FileReply::Collision { id, path: remote, replaceable },
        sftp::Reply::Downloaded { id, local } => FileReply::Downloaded { id, local },
        sftp::Reply::Uploaded { id, remote } => FileReply::Uploaded { id, remote },
        sftp::Reply::Changed { dir } => FileReply::Changed { dir },
        sftp::Reply::Editing { id, local } => FileReply::Editing { id, local },
        sftp::Reply::Saved { id, remote, .. } => FileReply::Saved { id, remote },
        sftp::Reply::SaveFailed { id, error } => FileReply::SaveFailed { id, error: aster_core::i18n::ssh_error(&error) },
        sftp::Reply::Failed { id, error } => FileReply::Failed { id, error: aster_core::i18n::ssh_error(&error) },
    }
}

pub fn file_request(request: FileRequest, downloads: &std::path::Path) -> sftp::Request {
    match request {
        FileRequest::List { id, paths } => sftp::Request::List { id, paths },
        FileRequest::OpenLink { id, path } => sftp::Request::OpenLink { id, path },
        FileRequest::View { remote, preview, target } => sftp::Request::View { remote, preview, target },
        FileRequest::Download { id, remote, choice } => sftp::Request::Download { id, remote, dir: downloads.to_owned(), choice },
        FileRequest::PasteImage { id, local } => sftp::Request::PasteImage { id, local },
        FileRequest::Upload { id, local, dir, choice } => sftp::Request::Upload { id, local, dir, choice },
        FileRequest::Mkdir(path) => sftp::Request::Mkdir { path },
        FileRequest::Remove { path, dir } => sftp::Request::Remove { path, dir },
        FileRequest::Rename { from, to } => sftp::Request::Rename { from, to },
        FileRequest::Edit { id, remote } => sftp::Request::Edit { id, remote, dir: aster_ssh::edit_copies::directory() },
        FileRequest::Chmod { path, mode, recursive } => sftp::Request::Chmod { path, mode, recursive },
        FileRequest::Cancel(id) => sftp::Request::Cancel { id },
    }
}

pub struct Options {
    pub profile_id: String,
    pub profile: aster_core::profile::SshOptions,
    pub jump_profiles: aster_ssh::client::JumpProfiles,
    pub cwd: Option<String>,
    pub clear_after_connect: bool,
    pub x11_display: String,
    pub share: bool,
    pub forward_agent: bool,
    pub verify_host_keys: bool,
    pub windows_agent: aster_core::config::WindowsAgent,
    pub agent_pipe: String,
    pub remember: bool,
    pub secrets: Arc<dyn Secrets>,
}

pub fn password_key(destination: &str, profile: &aster_core::profile::SshOptions, home: &std::path::Path) -> io::Result<Option<String>> {
    let dest = aster_ssh::destination::try_resolve_file(destination, &home.join(".ssh"), home, "", profile)?;
    Ok((!dest.user.trim().is_empty()).then(|| aster_ssh::secrets::password_key(&dest.user, &dest.host, dest.port)))
}

fn sort_key_files(entries: &mut [(String, bool)]) {
    entries.sort_by_cached_key(|(name, dir)| (!dir, name.to_lowercase(), name.clone()));
}

pub type KeyFiles = (PathBuf, Vec<(String, bool)>);

pub fn key_files(directory: Option<PathBuf>, home: Option<PathBuf>) -> std::io::Result<KeyFiles> {
    let directory = match directory {
        Some(path) => path,
        None => {
            let home = home.ok_or(std::io::ErrorKind::NotFound)?;
            let ssh = home.join(".ssh");
            if ssh.is_dir() { ssh } else { home }
        }
    };
    let mut entries: Vec<_> = std::fs::read_dir(&directory)?.filter_map(Result::ok).filter_map(|entry| {
        let kind = entry.path().metadata().ok()?.file_type();
        if !kind.is_file() && !kind.is_dir() { return None; }
        Some((entry.file_name().into_string().ok()?, kind.is_dir()))
    }).collect();
    sort_key_files(&mut entries);
    Ok((directory, entries))
}

pub fn connect<P: aster_platform::Platform>(destination: &str, cols: u16, rows: u16, env_term: Option<&str>, home: Option<PathBuf>, options: Options) -> Remote {
    let home = home.unwrap_or_default();
    let req = Request {
        resolve: P::resolve_host,
        profile_id: options.profile_id,
        destination: destination.to_owned(),
        cols,
        rows,
        profile: options.profile,
        jump_profiles: options.jump_profiles,
        env_term: env_term.map(str::to_owned),
        cwd: options.cwd,
        clear_after_connect: options.clear_after_connect,
        x11_display: options.x11_display,
        ssh_dir: home.join(".ssh"),
        home,
        use_agent: true,
        share: options.share,
        secrets: Some(options.secrets),
        remember: options.remember,
        forward_agent: options.forward_agent,
        verify_host_keys: options.verify_host_keys,
        windows_agent: options.windows_agent,
        agent_pipe: options.agent_pipe,
        interactive_panel: true,
    };
    let (conn, client, drain) = client::start_with_notifications(req, aster_core::i18n::ssh_error, aster_core::i18n::ssh_diagnostic, Some(P::proxy_command));
    let exit = conn.exit;
    let spawned = Spawned {
        pty: Box::new(Channel { input: conn.input.clone(), shell_open: conn.shell_open }),
        reader: Box::new(Output::ssh(conn.output, drain)),
        writer: Box::new(Keys(conn.input.clone())),
        raw: None,
        wait: Box::new(move || exit.recv().ok().flatten()),
    };
    let (control, tickets) = crate::remote_reads::Control::new(conn.input, client);
    Remote { spawned, control, tickets, files: conn.files, events: conn.events }
}

#[cfg(test)]
#[path = "../test/remote.rs"]
mod tests;
