use crate::client::*;
use crate::console::Input;
use russh::keys::PublicKey;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use russh::server::{self, Auth, Msg, Session};
use russh::{Channel, ChannelId};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use std::borrow::Cow;

pub const HOST_KEY: &str = include_str!("keys/host");
pub const CLIENT_KEY: &str = include_str!("keys/client");
pub const CLIENT_PUB: &str = include_str!("keys/client.pub");

type Subsystem = crossbeam_channel::Sender<(server::Handle, ChannelId)>;

#[derive(Clone, Default)]
pub struct Seen {
    pub banner: Arc<std::sync::Mutex<Option<String>>>,
    pub hold_login: Arc<std::sync::atomic::AtomicBool>,
    pub login_ready: Arc<tokio::sync::Notify>,
    pub login_resume: Arc<tokio::sync::Notify>,
    pub shell_wait: Arc<std::sync::atomic::AtomicBool>,
    pub shell_started: Arc<tokio::sync::Notify>,
    pub shell_resume: Arc<tokio::sync::Notify>,
    pub applied: Arc<AtomicUsize>,
    pub logins: Arc<AtomicUsize>,
    pub lose_open: Arc<std::sync::atomic::AtomicBool>,
    pub subsystem: Arc<std::sync::Mutex<Option<Subsystem>>>,
    pub refuse_next: Arc<std::sync::atomic::AtomicBool>,
    pub bulk: Arc<std::sync::Mutex<Option<crossbeam_channel::Sender<Channel<Msg>>>>>,
    pub marker: Arc<std::sync::Mutex<Option<crossbeam_channel::Sender<()>>>>,
    pub hold_open: Arc<std::sync::Mutex<Option<crossbeam_channel::Sender<server::ChannelOpenHandle>>>>,
    pub hold_info: Arc<std::sync::Mutex<Option<crossbeam_channel::Sender<()>>>>,
    pub sizes: Arc<std::sync::Mutex<Vec<(u32, u32)>>>,
    pub names: Arc<std::sync::Mutex<HashMap<&'static str, &'static str>>>,
    pub prompts: Arc<std::sync::Mutex<Vec<&'static str>>>,
    pub answers: Arc<std::sync::Mutex<Vec<String>>>,
    pub password_then_interactive: Arc<std::sync::atomic::AtomicBool>,
    pub key_then_password: Arc<std::sync::atomic::AtomicBool>,
    pub refuse_shell: Arc<std::sync::atomic::AtomicBool>,
    pub terms: Arc<std::sync::Mutex<Vec<String>>>,
    pub tunnels: Arc<std::sync::Mutex<Vec<String>>>,
    pub ended: Arc<std::sync::Mutex<Option<crossbeam_channel::Sender<()>>>>,
}

struct Server {
    seen: Seen,
    client_key: PublicKey,
    sessions: Vec<ChannelId>,
    channels: HashMap<ChannelId, Channel<Msg>>,
    forwards: HashMap<(String, u32), tokio::task::JoinHandle<()>>,
    files: Option<PathBuf>,
    interactive: Option<u8>,
}

impl Drop for Server {
    fn drop(&mut self) {
        for task in self.forwards.values() { task.abort(); }
        if let Some(ended) = self.seen.ended.lock().unwrap().take() { let _ = ended.send(()); }
    }
}

impl server::Handler for Server {
    type Error = russh::Error;

    async fn authentication_banner(&mut self) -> Result<Option<String>, Self::Error> {
        Ok(self.seen.banner.lock().unwrap().take())
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        let correct = user == "ann" && password == "secret";
        if correct { self.seen.logins.fetch_add(1, Ordering::SeqCst); }
        if correct && self.seen.password_then_interactive.load(Ordering::Relaxed) {
            self.interactive = Some(0);
            return Ok(Auth::Reject { proceed_with_methods: Some(russh::MethodSet::from(&[russh::MethodKind::KeyboardInteractive][..])), partial_success: true });
        }
        Ok(if correct { Auth::Accept } else {
            Auth::Reject { proceed_with_methods: Some(russh::MethodSet::from(&[russh::MethodKind::Password][..])), partial_success: false }
        })
    }

    async fn auth_keyboard_interactive<'a>(&'a mut self, user: &str, _: &str, response: Option<server::Response<'a>>) -> Result<Auth, Self::Error> {
        let Some(round) = self.interactive.as_mut().filter(|_| user == "ann") else { return Ok(Auth::reject()) };
        let responses = response.map(|answers| answers.collect::<Vec<_>>());
        let labels = self.seen.prompts.lock().unwrap().clone();
        if !labels.is_empty() {
            if let Some([answer]) = responses.as_deref() {
                self.seen.answers.lock().unwrap().push(String::from_utf8_lossy(answer).into_owned());
                if answer.as_ref() != b"secret" {
                    *round = 0;
                    return Ok(Auth::Reject { proceed_with_methods: Some(russh::MethodSet::from(&[russh::MethodKind::KeyboardInteractive][..])), partial_success: false });
                }
                *round += 1;
            } else { *round = 0; }
            return Ok(match labels.get(usize::from(*round)) {
                Some(label) => Auth::Partial { name: "".into(), instructions: "".into(), prompts: vec![(Cow::Borrowed(*label), false)].into() },
                None => Auth::Accept,
            });
        }
        Ok(match (*round, responses.as_deref()) {
            (0, None) => Auth::Partial {
                name: "Sign in to the SSH server".into(), instructions: "See https://example.test/device for instructions.".into(),
                prompts: vec![(Cow::Borrowed("Account label"), true), (Cow::Borrowed("Password"), false)].into(),
            },
            (0, Some([account, password])) if account.as_ref() == b"office" && password.as_ref() == b"secret" => {
                *round = 1;
                Auth::Partial { name: "Verification".into(), instructions: "Enter the verification code.".into(),
                    prompts: vec![(Cow::Borrowed("Code"), false)].into() }
            }
            (1, Some([code])) if code.as_ref() == b"123456" => {
                if self.seen.hold_login.load(Ordering::SeqCst) {
                    self.seen.login_ready.notify_one();
                    self.seen.login_resume.notified().await;
                }
                Auth::Accept
            }
            _ => Auth::reject(),
        })
    }

    async fn auth_publickey(&mut self, user: &str, key: server::VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        if user == "ann" && key.public_key.key_data() == self.client_key.key_data() && self.seen.key_then_password.load(Ordering::Relaxed) {
            return Ok(Auth::Reject { proceed_with_methods: Some(russh::MethodSet::from(&[russh::MethodKind::Password][..])), partial_success: true });
        }
        Ok(if user == "ann" && key.public_key.key_data() == self.client_key.key_data() { Auth::Accept } else { Auth::reject() })
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: server::ChannelOpenHandle, _session: &mut Session) -> Result<(), Self::Error> {
        if self.seen.refuse_next.swap(false, Ordering::SeqCst) {
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        }
        self.sessions.push(channel.id());
        self.channels.insert(channel.id(), channel);
        if let Some(wait) = self.seen.hold_open.lock().unwrap().take() {
            let _ = wait.send(reply);
            return Ok(());
        }
        reply.accept().await;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn pty_request(&mut self, _c: ChannelId, term: &str, cols: u32, rows: u32, _pw: u32, _ph: u32, _modes: &[(russh::Pty, u32)], _s: &mut Session) -> Result<(), Self::Error> {
        self.seen.terms.lock().unwrap().push(term.to_owned());
        self.seen.sizes.lock().unwrap().push((cols, rows));
        Ok(())
    }

    async fn window_change_request(&mut self, _c: ChannelId, cols: u32, rows: u32, _pw: u32, _ph: u32, _s: &mut Session) -> Result<(), Self::Error> {
        self.seen.sizes.lock().unwrap().push((cols, rows));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn channel_open_direct_tcpip(&mut self, channel: Channel<Msg>, host: &str, port: u32, _oa: &str, _op: u32, reply: server::ChannelOpenHandle, _s: &mut Session) -> Result<(), Self::Error> {
        self.seen.tunnels.lock().unwrap().push(format!("{host}:{port}"));
        let target = tokio::net::TcpStream::connect((host.to_owned(), port as u16)).await;
        let Ok(mut target) = target else { return Ok(()) };
        reply.accept().await;
        tokio::spawn(async move {
            let mut stream = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut target).await;
        });
        Ok(())
    }

    async fn subsystem_request(&mut self, channel: ChannelId, name: &str, session: &mut Session) -> Result<(), Self::Error> {
        let (Some(root), Some(ch)) = (self.files.clone(), self.channels.remove(&channel)) else {
            session.channel_failure(channel)?;
            return Ok(());
        };
        if name != "sftp" {
            session.channel_failure(channel)?;
            return Ok(());
        }
        self.sessions.retain(|c| *c != channel);
        session.channel_success(channel)?;
        if let Some(opened) = &*self.seen.subsystem.lock().unwrap() { let _ = opened.send((session.handle(), channel)); }
        let mut fs = Fs::new(root);
        fs.names = self.seen.names.lock().unwrap().clone();
        if self.seen.lose_open.swap(false, Ordering::SeqCst) { fs.publish_fault = Some(PublishFault::LostOpen); }
        tokio::spawn(russh_sftp::server::run(ch.into_stream(), fs));
        Ok(())
    }

    async fn tcpip_forward(&mut self, address: &str, port: &mut u32, session: &mut Session) -> Result<bool, Self::Error> {
        let Ok(listener) = tokio::net::TcpListener::bind((address.to_owned(), *port as u16)).await else { return Ok(false) };
        *port = listener.local_addr().map(|a| a.port() as u32).unwrap_or(*port);
        let (handle, address, bound) = (session.handle(), address.to_owned(), *port);
        let key = (address.clone(), bound);
        let task = tokio::spawn(async move {
            while let Ok((mut socket, peer)) = listener.accept().await {
                let (handle, address) = (handle.clone(), address.clone());
                tokio::spawn(async move {
                    if let Ok(ch) = handle.channel_open_forwarded_tcpip(address, bound, peer.ip().to_string(), peer.port() as u32).await {
                        let mut stream = ch.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut stream, &mut socket).await;
                    }
                });
            }
        });
        self.forwards.insert(key, task);
        Ok(true)
    }

    async fn cancel_tcpip_forward(&mut self, address: &str, port: u32, _: &mut Session) -> Result<bool, Self::Error> {
        let Some(task) = self.forwards.remove(&(address.into(), port)) else { return Ok(false) };
        task.abort();
        let _ = task.await;
        Ok(true)
    }

    async fn agent_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<bool, Self::Error> {
        let handle = session.handle();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let reply = match handle.channel_open_agent().await {
                Ok(agent) => {
                    let mut stream = agent.into_stream();
                    let mut buf = [0u8; 4];
                    match stream.write_all(b"ping").await {
                        Ok(()) => match stream.read_exact(&mut buf).await {
                            Ok(_) => String::from_utf8_lossy(&buf).into_owned(),
                            Err(e) => format!("read failed: {e}"),
                        },
                        Err(e) => format!("write failed: {e}"),
                    }
                }
                Err(e) => format!("refused: {e}"),
            };
            let _ = handle.data(channel, format!("agent said {reply}
").into_bytes()).await;
        });
        Ok(true)
    }

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        if self.seen.shell_wait.load(Ordering::SeqCst) {
            self.seen.shell_started.notify_one();
            self.seen.shell_resume.notified().await;
            if self.seen.refuse_shell.load(Ordering::SeqCst) {
                session.channel_failure(channel)?;
            } else {
                session.data(channel, &b"Only SFTP connections are allowed.\n"[..])?;
                session.exit_status_request(channel, 1)?;
                session.close(channel)?;
            }
            return Ok(());
        }
        if self.seen.refuse_shell.load(Ordering::Relaxed) {
            session.channel_success(channel)?;
            session.data(channel, &b"Welcome\r\n"[..])?;
            session.data(channel, &b"This service allows sftp "[..])?;
            session.data(channel, &b"connections only.\r\n"[..])?;
            session.exit_status_request(channel, 1)?;
            session.close(channel)?;
            return Ok(());
        }
        session.data(channel, &b"welcome\r\n"[..])?;
        Ok(())
    }

    async fn exec_request(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        if data == b"echo $SHELL" || data.starts_with(b"sh -c 'cd ") || data.starts_with(b"sh -c 'set -eu") {
            if data == b"echo $SHELL" { session.data(channel, &b"/bin/bash\n"[..])?; }
            else if data.starts_with(b"sh -c 'cd ") { session.data(channel, &b"0"[..])?; }
            else { self.seen.applied.fetch_add(1, Ordering::SeqCst); }
            session.exit_status_request(channel, 0)?;
            session.close(channel)?;
            return Ok(());
        }
        if data == b"sh -c 'uname -a; uptime; free -h 2>/dev/null; df -h . 2>/dev/null; exit 0'" {
            if let Some(ready) = self.seen.hold_info.lock().unwrap().take() {
                let _ = ready.send(());
                return Ok(());
            }
            session.data(channel, &b"system information\n"[..])?;
            session.exit_status_request(channel, 0)?;
            session.close(channel)?;
            return Ok(());
        }
        session.data(channel, data.to_vec())?;
        Ok(())
    }

    async fn x11_request(&mut self, channel: ChannelId, single: bool, protocol: &str, cookie: &str, screen: u32, session: &mut Session) -> Result<(), Self::Error> {
        if !single && protocol == "MIT-MAGIC-COOKIE-1" && cookie.len() == 32 && cookie.bytes().all(|c| c.is_ascii_hexdigit()) && screen == 3 {
            session.channel_success(channel)?;
        } else {
            session.channel_failure(channel)?;
        }
        Ok(())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        if !self.sessions.contains(&channel) {
            return Ok(());
        }
        if data == b"bulk output\r" {
            let sender = self.seen.bulk.lock().unwrap().take().unwrap();
            let _ = sender.send(self.channels.remove(&channel).unwrap());
        } else if data == b"pause reader\r" {
            for i in 0..96 {
                session.data(channel, vec![i; 8192])?;
            }
        } else if data == b"marker\r" {
            if let Some(tx) = self.seen.marker.lock().unwrap().take() { let _ = tx.send(()); }
        } else if data == b"close without status\r" {
            session.close(channel)?;
        } else if data == b"clean exit\r" {
            session.exit_status_request(channel, 0)?;
            session.close(channel)?;
        } else if data == b"exit\r" {
            session.exit_status_request(channel, 7)?;
            session.close(channel)?;
        } else {
            session.data(channel, format!("got:{}\r\n", String::from_utf8_lossy(data).trim_end()).into_bytes())?;
        }
        Ok(())
    }
}

pub struct Fixture {
    seen: Seen,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
    _directory: Option<TestDirectory>,
}

impl std::ops::Deref for Fixture {
    type Target = Seen;
    fn deref(&self) -> &Seen { &self.seen }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() { let _ = shutdown.send(()); }
        if let Some(worker) = self.worker.take() {
            let result = worker.join();
            if !std::thread::panicking() { result.unwrap(); }
        }
    }
}

pub fn serve() -> (u16, Fixture) {
    serve_files(None)
}

pub fn serve_files(files: Option<PathBuf>) -> (u16, Fixture) {
    serve_with(files, false)
}

pub fn serve_interactive() -> (u16, Fixture) {
    serve_with(None, true)
}

fn serve_with(files: Option<PathBuf>, interactive: bool) -> (u16, Fixture) {
    let seen = Seen::default();
    let shared = seen.clone();
    let (port_tx, port_rx) = std::sync::mpsc::channel();
    let (shutdown, mut stop) = tokio::sync::oneshot::channel();
    let directory = files.as_ref().and_then(|path| DIRECTORIES.with(|dirs| {
        let mut dirs = dirs.borrow_mut();
        let index = dirs.iter().position(|dir| &dir.0 == path)?;
        Some(dirs.swap_remove(index))
    }));
    let worker = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            port_tx.send(listener.local_addr().unwrap().port()).unwrap();
            let config = Arc::new(server::Config {
                keys: vec![russh::keys::PrivateKey::from_openssh(HOST_KEY).unwrap()],
                auth_rejection_time: Duration::from_millis(1),
                auth_rejection_time_initial: Some(Duration::ZERO),
                ..Default::default()
            });
            let client_key = PublicKey::from_openssh(CLIENT_PUB.trim()).unwrap();
            loop {
                let (socket, _) = tokio::select! {
                    _ = &mut stop => break,
                    result = listener.accept() => result.unwrap(),
                };
                let handler = Server { seen: shared.clone(), client_key: client_key.clone(), sessions: Vec::new(), channels: HashMap::new(), forwards: HashMap::new(), files: files.clone(), interactive: interactive.then_some(0) };
                let config = config.clone();
                tokio::spawn(async move {
                    if let Ok(running) = server::run_stream(config, socket, handler).await {
                        let _ = running.await;
                    }
                });
            }
        });
    });
    (port_rx.recv().unwrap(), Fixture { seen, shutdown: Some(shutdown), worker: Some(worker), _directory: directory })
}

struct TestDirectory(PathBuf);

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

thread_local! {
    static DIRECTORIES: std::cell::RefCell<Vec<TestDirectory>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn temp_ssh_dir() -> PathBuf {
    let base = std::env::temp_dir();
    let dir = base.join(format!("ssh-{:016x}", getrandom::u64().unwrap()));
    crate::edit_copies::private_directory(&dir).unwrap();
    DIRECTORIES.with(|dirs| dirs.borrow_mut().push(TestDirectory(dir.clone())));
    dir
}

pub fn request(destination: String, ssh_dir: PathBuf) -> Request {
    Request { destination, cols: 90, rows: 25, home: ssh_dir.clone(), ssh_dir, ..Request::default() }
}

pub struct Pane {
    pub conn: Connection,
    pub seen: String,
}

impl Pane {
    pub fn wait_for(&mut self, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.seen.contains(text) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.conn.output.recv_timeout(left) {
                Ok(bytes) => self.seen.push_str(&String::from_utf8_lossy(&bytes)),
                Err(_) => panic!("{text:?} never appeared in {:?}", self.seen),
            }
        }
    }

    pub fn send(&self, text: &str) {
        self.conn.input.send(Input::Data(text.as_bytes().to_vec())).unwrap();
    }

    pub fn trust_host_key(&self) {
        self.answer_host_key(crate::console::HostKeyDecision::Trust);
    }

    pub fn answer_host_key(&self, decision: crate::console::HostKeyDecision) -> crate::console::HostKeyPrompt {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let crate::console::SshEvent::HostKey(prompt) = self.conn.events.recv_deadline(deadline).expect("a host key prompt") {
                let answer = crate::console::HostKeyAnswer { id: prompt.id, decision };
                self.conn.input.send(Input::HostKey(answer)).unwrap();
                return prompt;
            }
        }
    }

    pub fn exit(&self) -> u32 {
        self.conn.exit.recv_timeout(Duration::from_secs(10)).unwrap().unwrap_or(crate::client::FAILED)
    }
}

pub fn connect_to(port: u16, ssh_dir: PathBuf) -> Pane {
    Pane { conn: start(request(format!("ann@127.0.0.1:{port}"), ssh_dir)), seen: String::new() }
}


pub struct Fs {
    root: PathBuf,
    dirs: HashMap<String, bool>,
    files: HashMap<String, std::fs::File>,
    next: u64,
    pub names: HashMap<&'static str, &'static str>,
    pub publish_fault: Option<PublishFault>,
    pub gate_open: Option<String>,
    pub dir_events: Option<tokio::sync::mpsc::UnboundedSender<bool>>,
    pub first_change: Option<tokio::sync::oneshot::Sender<tokio::sync::oneshot::Sender<()>>>,
    pub cancel_open: Option<(bool, Arc<tokio_util::sync::CancellationToken>)>,
    pub fail_writes: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PublishFault { LostOpen, LostTruncate, LostRename, LostInstall, ModeChanged, ShortSource, Overwrite, Install, Write, DirectoryDenied, ReadOnly, ForeignOwner, Cleanup, Restore, NewMode, SpecialMode, Replaced, Unanswered }

impl Fs {
    pub fn new(root: PathBuf) -> Self {
        Self { root, dirs: HashMap::new(), files: HashMap::new(), next: 0, names: HashMap::new(), publish_fault: None, gate_open: None, dir_events: None, first_change: None, cancel_open: None, fail_writes: None }
    }

    async fn changed(&mut self) {
        if let Some(notify) = self.first_change.take() {
            let (resume, wait) = tokio::sync::oneshot::channel();
            let _ = notify.send(resume);
            let _ = wait.await;
        }
    }

    fn local(&self, path: &str) -> Result<PathBuf, russh_sftp::protocol::StatusCode> {
        self.checked(path, false)
    }

    pub(crate) fn checked(&self, path: &str, allow_leaf_link: bool) -> Result<PathBuf, russh_sftp::protocol::StatusCode> {
        use russh_sftp::protocol::StatusCode::PermissionDenied;
        let mut local = self.root.clone();
        let mut parts = path.split('/').filter(|s| !matches!(*s, "" | ".")).peekable();
        while let Some(part) = parts.next() {
            let part = self.names.iter().find(|(_, shown)| **shown == part).map_or(part, |(stored, _)| stored);
            if crate::sftp::local_name(part) != part { return Err(PermissionDenied); }
            local.push(part);
            if allow_leaf_link && parts.peek().is_none() { break; }
            match local.symlink_metadata() {
                Ok(meta) if meta.is_symlink() => return Err(PermissionDenied),
                #[cfg(windows)]
                Ok(meta) if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 => return Err(PermissionDenied),
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(code(error)),
                _ => {}
            }
        }
        Ok(local)
    }

    fn handle(&mut self) -> String {
        self.next += 1;
        self.next.to_string()
    }
}

fn attrs(meta: &std::fs::Metadata) -> russh_sftp::protocol::FileAttributes {
    let mut a = russh_sftp::protocol::FileAttributes::empty();
    a.size = Some(meta.len());
    a.permissions = Some(if meta.is_dir() { 0o040755 } else { 0o100644 });
    a.mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as u32);
    a
}

fn status(id: u32) -> russh_sftp::protocol::Status {
    russh_sftp::protocol::Status { id, status_code: russh_sftp::protocol::StatusCode::Ok, error_message: "Ok".into(), language_tag: "en-US".into() }
}

fn code(e: std::io::Error) -> russh_sftp::protocol::StatusCode {
    match e.kind() {
        std::io::ErrorKind::NotFound => russh_sftp::protocol::StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => russh_sftp::protocol::StatusCode::PermissionDenied,
        _ => russh_sftp::protocol::StatusCode::Failure,
    }
}

impl russh_sftp::server::Handler for Fs {
    type Error = russh_sftp::protocol::StatusCode;

    async fn init(&mut self, _version: u32, _extensions: HashMap<String, String>) -> Result<russh_sftp::protocol::Version, Self::Error> {
        let mut version = russh_sftp::protocol::Version::new();
        if self.publish_fault.is_none() || self.publish_fault == Some(PublishFault::LostRename) {
            version.extensions.insert(russh_sftp::extensions::POSIX_RENAME.to_owned(), "1".to_owned());
        }
        if self.dir_events.is_some() {
            version.extensions.insert(russh_sftp::extensions::LIMITS.to_owned(), "1".to_owned());
        }
        Ok(version)
    }

    async fn extended(&mut self, id: u32, request: String, data: Vec<u8>) -> Result<russh_sftp::protocol::Packet, Self::Error> {
        if request == russh_sftp::extensions::LIMITS {
            let mut data = vec![0; 32];
            data[31] = 1;
            return Ok(russh_sftp::protocol::ExtendedReply { id, data }.into());
        }
        if request != russh_sftp::extensions::POSIX_RENAME { return Err(Self::Error::OpUnsupported); }
        let mut rest = data.as_slice();
        let mut path = || -> Result<String, Self::Error> {
            let (len, tail) = rest.split_first_chunk::<4>().ok_or(Self::Error::BadMessage)?;
            let (bytes, tail) = tail.split_at_checked(u32::from_be_bytes(*len) as usize).ok_or(Self::Error::BadMessage)?;
            rest = tail;
            String::from_utf8(bytes.to_vec()).map_err(|_| Self::Error::BadMessage)
        };
        let (from, to) = (path()?, path()?);
        std::fs::rename(self.local(&from)?, self.local(&to)?).map_err(code)?;
        if self.publish_fault == Some(PublishFault::LostRename) { return Err(Self::Error::ConnectionLost); }
        Ok(status(id).into())
    }

    async fn setstat(&mut self, id: u32, path: String, attrs: russh_sftp::protocol::FileAttributes) -> Result<russh_sftp::protocol::Status, Self::Error> {
        if self.publish_fault == Some(PublishFault::SpecialMode) && attrs.permissions != Some(0o7755) { return Err(Self::Error::Failure); }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Some(mode) = attrs.permissions { std::fs::set_permissions(self.local(&path)?, std::fs::Permissions::from_mode(mode)).map_err(code)?; }
        }
        #[cfg(not(unix))]
        let _ = (path, attrs);
        self.changed().await;
        Ok(status(id))
    }

    fn unimplemented(&self) -> Self::Error {
        russh_sftp::protocol::StatusCode::OpUnsupported
    }

    async fn realpath(&mut self, id: u32, path: String) -> Result<russh_sftp::protocol::Name, Self::Error> {
        self.local(&path)?;
        let path = if path == "." || path.is_empty() { "/".to_owned() } else { path };
        Ok(russh_sftp::protocol::Name { id, files: vec![russh_sftp::protocol::File::dummy(path)] })
    }

    async fn opendir(&mut self, id: u32, path: String) -> Result<russh_sftp::protocol::Handle, Self::Error> {
        let local = self.local(&path)?;
        if !local.is_dir() {
            return Err(russh_sftp::protocol::StatusCode::NoSuchFile);
        }
        if let Some(events) = &self.dir_events { let _ = events.send(true); }
        let handle = format!("d{}", self.handle());
        self.dirs.insert(format!("{handle}\n{path}"), false);
        Ok(russh_sftp::protocol::Handle { id, handle: format!("{handle}\n{path}").into() })
    }

    async fn readdir(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle) -> Result<russh_sftp::protocol::Name, Self::Error> {
        let handle = String::from_utf8_lossy(handle.as_bytes()).into_owned();
        let done = self.dirs.get_mut(&handle).ok_or(russh_sftp::protocol::StatusCode::Failure)?;
        if *done {
            if self.dir_events.is_some() { self.changed().await; }
            return Err(russh_sftp::protocol::StatusCode::Eof);
        }
        *done = true;
        let path = handle.split_once('\n').map(|(_, p)| p.to_owned()).unwrap_or_default();
        let mut files = Vec::new();
        for e in std::fs::read_dir(self.local(&path)?).map_err(code)?.flatten() {
            let meta = e.metadata().map_err(code)?;
            let name = e.file_name().to_string_lossy().into_owned();
            let name = self.names.get(name.as_str()).map_or(name, |shown| (*shown).to_owned());
            files.push(russh_sftp::protocol::File::new(name, attrs(&meta)));
        }
        Ok(russh_sftp::protocol::Name { id, files })
    }

    async fn open(&mut self, id: u32, filename: String, pflags: russh_sftp::protocol::OpenFlags, _a: russh_sftp::protocol::FileAttributes) -> Result<russh_sftp::protocol::Handle, Self::Error> {
        if self.gate_open.as_deref() == Some(&filename) { self.changed().await; }
        if let Some((direct, cancel)) = &self.cancel_open {
            let replacing = pflags.contains(russh_sftp::protocol::OpenFlags::TRUNCATE);
            if (*direct && replacing) || (!direct && filename.contains(".aster-upload-")) {
                cancel.cancel();
            }
        }
        if filename.contains(".aster-upload-") {
            if matches!(self.publish_fault, Some(PublishFault::DirectoryDenied | PublishFault::LostOpen | PublishFault::LostTruncate)) { return Err(Self::Error::PermissionDenied); }
            if self.publish_fault == Some(PublishFault::NewMode) && _a.permissions != Some(0o666) { return Err(Self::Error::Failure); }
        }
        let options: std::fs::OpenOptions = pflags.into();
        let file = options.open(self.local(&filename)?).map_err(code)?;
        let handle = format!("f{}", self.handle());
        self.files.insert(handle.clone(), file);
        if self.publish_fault == Some(PublishFault::LostOpen) && pflags.contains(russh_sftp::protocol::OpenFlags::WRITE) { return Err(Self::Error::ConnectionLost); }
        Ok(russh_sftp::protocol::Handle { id, handle: handle.into() })
    }

    async fn fsetstat(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle, attrs: russh_sftp::protocol::FileAttributes) -> Result<russh_sftp::protocol::Status, Self::Error> {
        let handle = String::from_utf8_lossy(handle.as_bytes());
        let file = self.files.get(handle.as_ref()).ok_or(Self::Error::Failure)?;
        file.set_len(attrs.size.ok_or(Self::Error::OpUnsupported)?).map_err(code)?;
        if let Some((true, cancel)) = &self.cancel_open { cancel.cancel(); }
        if self.publish_fault == Some(PublishFault::LostTruncate) { return Err(Self::Error::ConnectionLost); }
        Ok(status(id))
    }

    async fn read(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle, offset: u64, len: u32) -> Result<russh_sftp::protocol::Data, Self::Error> {
        let handle = String::from_utf8_lossy(handle.as_bytes()).into_owned();
        use std::io::{Read, Seek, SeekFrom};
        let file = self.files.get_mut(&handle).ok_or(russh_sftp::protocol::StatusCode::Failure)?;
        file.seek(SeekFrom::Start(offset)).map_err(code)?;
        if len > 1024 * 1024 { return Err(Self::Error::Failure); }
        let mut data = vec![0u8; len as usize];
        let n = file.read(&mut data).map_err(code)?;
        if n == 0 {
            return Err(russh_sftp::protocol::StatusCode::Eof);
        }
        data.truncate(n);
        Ok(russh_sftp::protocol::Data { id, data })
    }

    async fn write(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle, offset: u64, data: Vec<u8>) -> Result<russh_sftp::protocol::Status, Self::Error> {
        let handle = String::from_utf8_lossy(handle.as_bytes()).into_owned();
        if self.fail_writes.as_ref().is_some_and(|count| count.load(std::sync::atomic::Ordering::SeqCst) > 0 && count.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) > 0) {
            return Err(Self::Error::Failure);
        }
        if self.publish_fault == Some(PublishFault::Write) { return Err(Self::Error::Failure); }
        use std::io::{Seek, SeekFrom, Write};
        let file = self.files.get_mut(&handle).ok_or(russh_sftp::protocol::StatusCode::Failure)?;
        file.seek(SeekFrom::Start(offset)).map_err(code)?;
        file.write_all(&data).map_err(code)?;
        Ok(status(id))
    }

    async fn close(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle) -> Result<russh_sftp::protocol::Status, Self::Error> {
        let handle = String::from_utf8_lossy(handle.as_bytes()).into_owned();
        self.files.remove(&handle);
        if self.dirs.remove(&handle).is_some() {
            if let Some(events) = &self.dir_events { let _ = events.send(false); }
        }
        if self.gate_open.as_deref() == Some("close") { self.changed().await; }
        Ok(status(id))
    }

    async fn stat(&mut self, id: u32, path: String) -> Result<russh_sftp::protocol::Attrs, Self::Error> {
        let meta = std::fs::metadata(self.local(&path)?).map_err(code)?;
        let mut attrs = attrs(&meta);
        if self.publish_fault == Some(PublishFault::ShortSource) {
            match path.as_str() {
                "/conf" => attrs.size = Some(128 * 1024),
                "/tree/a" => attrs.size = Some(1),
                "/tree/b" => attrs.size = Some(3),
                _ => {}
            }
        }
        if path == "/conf" && self.publish_fault == Some(PublishFault::ModeChanged) { attrs.permissions = Some(0o100644); }
        if path == "/conf" && self.publish_fault == Some(PublishFault::ReadOnly) { attrs.permissions = Some(0o100444); }
        if path == "/conf" && self.publish_fault == Some(PublishFault::SpecialMode) { attrs.permissions = Some(0o107755); }
        if self.publish_fault == Some(PublishFault::ForeignOwner) {
            attrs.uid = Some(if path == "/conf" { 1050 } else { 1000 });
            attrs.gid = Some(1000);
        }
        Ok(russh_sftp::protocol::Attrs { id, attrs })
    }

    async fn lstat(&mut self, id: u32, path: String) -> Result<russh_sftp::protocol::Attrs, Self::Error> {
        self.stat(id, path).await
    }

    async fn mkdir(&mut self, id: u32, path: String, _a: russh_sftp::protocol::FileAttributes) -> Result<russh_sftp::protocol::Status, Self::Error> {
        std::fs::create_dir(self.local(&path)?).map_err(code)?;
        Ok(status(id))
    }

    async fn rmdir(&mut self, id: u32, path: String) -> Result<russh_sftp::protocol::Status, Self::Error> {
        std::fs::remove_dir(self.local(&path)?).map_err(code)?;
        Ok(status(id))
    }

    async fn remove(&mut self, id: u32, filename: String) -> Result<russh_sftp::protocol::Status, Self::Error> {
        if filename.contains(".aster-backup-") && self.publish_fault == Some(PublishFault::Cleanup) { return Err(Self::Error::PermissionDenied); }
        std::fs::remove_file(self.checked(&filename, true)?).map_err(code)?;
        self.changed().await;
        Ok(status(id))
    }

    async fn rename(&mut self, id: u32, oldpath: String, newpath: String) -> Result<russh_sftp::protocol::Status, Self::Error> {
        if self.publish_fault == Some(PublishFault::LostRename) || self.publish_fault == Some(PublishFault::LostInstall) && oldpath.contains(".aster-backup-") {
            std::fs::write(self.root.join("unexpected-retry"), []).unwrap();
        }
        if self.publish_fault == Some(PublishFault::ModeChanged) {
            self.publish_fault = Some(PublishFault::ReadOnly);
        }
        if self.publish_fault == Some(PublishFault::Unanswered) { return Err(Self::Error::ConnectionLost); }
        if self.publish_fault == Some(PublishFault::Replaced) && newpath == "/conf" && self.local(&newpath)?.exists() {
            std::fs::write(self.local(&newpath)?, b"changed elsewhere").map_err(code)?;
        }
        if self.publish_fault.is_some() && self.local(&newpath)?.exists() { return Err(Self::Error::Failure); }
        if self.publish_fault == Some(PublishFault::Restore) && oldpath.contains(".aster-backup-") { return Err(Self::Error::Failure); }
        if matches!(self.publish_fault, Some(PublishFault::Install | PublishFault::Restore)) && oldpath.contains(".aster-upload-") { return Err(Self::Error::Failure); }
        std::fs::rename(self.local(&oldpath)?, self.local(&newpath)?).map_err(code)?;
        if self.publish_fault == Some(PublishFault::LostInstall) && oldpath.contains(".aster-upload-") { return Err(Self::Error::ConnectionLost); }
        Ok(status(id))
    }
}

pub struct Link {
    pub rate: Option<usize>,
    pub delay: Duration,
    pub stalled: Arc<std::sync::atomic::AtomicBool>,
}

impl Link {
    async fn carry(&self, mut from: impl tokio::io::AsyncRead + Unpin, mut to: impl tokio::io::AsyncWrite + Unpin) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (queue, mut travelling) = tokio::sync::mpsc::unbounded_channel::<(tokio::time::Instant, Vec<u8>)>();
        let send = async move {
            let mut free = tokio::time::Instant::now();
            let mut chunk = vec![0; if self.rate.is_some() { 4096 } else { 64 * 1024 }];
            while let Ok(n @ 1..) = from.read(&mut chunk).await {
                if let Some(rate) = self.rate {
                    free = free.max(tokio::time::Instant::now() - Duration::from_millis(50)) + Duration::from_secs_f64(n as f64 / rate as f64);
                    tokio::time::sleep_until(free).await;
                }
                if queue.send((tokio::time::Instant::now() + self.delay, chunk[..n].to_vec())).is_err() { return; }
            }
        };
        let receive = async move {
            while let Some((due, bytes)) = travelling.recv().await {
                tokio::time::sleep_until(due).await;
                while self.stalled.load(Ordering::Relaxed) { tokio::time::sleep(Duration::from_millis(10)).await; }
                if to.write_all(&bytes).await.is_err() { return; }
            }
        };
        tokio::join!(send, receive);
    }

    pub async fn to(self, port: u16) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let entry = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (client, _) = listener.accept().await.unwrap();
            let server = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let ((client_read, client_write), (server_read, server_write)) = (client.into_split(), server.into_split());
            tokio::join!(self.carry(client_read, server_write), self.carry(server_read, client_write));
        });
        entry
    }
}

pub async fn sftp_session(port: u16) -> russh_sftp::client::SftpSession {
    sftp_session_with(port, crate::sftp::protocol()).await
}

pub async fn sftp_session_with(port: u16, config: russh_sftp::client::Config) -> russh_sftp::client::SftpSession {
    struct Accept;
    impl russh::client::Handler for Accept {
        type Error = russh::Error;
        async fn check_server_key(&mut self, _key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> { Ok(true) }
    }
    let mut connection = russh::client::connect(Arc::new(russh::client::Config::default()), ("127.0.0.1", port), Accept).await.unwrap();
    assert!(connection.authenticate_password("ann", "secret").await.unwrap().success());
    let channel = connection.channel_open_session().await.unwrap();
    channel.request_subsystem(true, "sftp").await.unwrap();
    russh_sftp::client::SftpSession::new_with_config(channel.into_stream(), config).await.unwrap()
}

#[test]
fn test_filesystem_bounds_paths_and_read_requests() {
    use russh_sftp::server::Handler;
    let root = temp_ssh_dir();
    let nested = root.join("tree");
    std::fs::create_dir(&nested).unwrap();
    let file = nested.join("known");
    std::fs::write(&file, b"data").unwrap();
    let mut fs = Fs::new(nested);
    fs.files.insert("open".into(), std::fs::File::open(file).unwrap());
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
        assert!(fs.stat(0, "/known".into()).await.is_ok());
        assert!(fs.stat(1, "/../tree/known".into()).await.is_err());
        assert!(fs.read(2, "open".into(), 0, 1_048_577).await.is_err());
        assert_eq!(fs.read(3, "open".into(), 0, 4).await.unwrap().data, b"data");
    });
    drop(fs);
    std::fs::remove_dir_all(root).unwrap();
}
