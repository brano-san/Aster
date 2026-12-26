use aster_proto::ssh_diagnostic::Diagnostic;
use crate::client_forwards::{ForwardWorker, LiveForwards};
use crate::console::{Console, Input, InteractiveChallenge, SshEvent, InteractivePrompt};
use crate::destination::{self, Destination};
use crate::known_hosts::Known;
use aster_proto::quote::login_shell_in;
use aster_proto::ssh::{SshAuth, SshOptions, SshProxy, WindowsAgent, VAULT_IDENTITY_PREFIX};
use aster_proto::ssh_forward::ForwardStatus;
use crossbeam_channel::Receiver;
use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::agent::client::AgentClient;
use russh::keys::agent::AgentIdentity;
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKey};
use russh::{ChannelMsg, Disconnect, MethodKind, MethodSet};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, OnceLock, Weak};
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::Mutex;

#[path = "sftp_channel.rs"]
mod sftp_channel;
use sftp_channel::FileChannel;

pub const FAILED: u32 = 255;
#[derive(Debug)]
pub(crate) enum SessionError {
    Permanent(String),
    Transport(String),
}

impl SessionError {
    fn message(&self) -> &str {
        match self { Self::Permanent(s) | Self::Transport(s) => s }
    }

    fn exit(&self, persistent: bool) -> Option<u32> {
        (!persistent || matches!(self, Self::Permanent(_))).then_some(FAILED)
    }

    pub(crate) fn io(error: &std::io::Error, message: String) -> Self {
        use std::io::ErrorKind::*;
        if matches!(error.kind(), ConnectionRefused | ConnectionReset | ConnectionAborted | NotConnected | NetworkDown | NetworkUnreachable | HostUnreachable | TimedOut | UnexpectedEof | BrokenPipe | WouldBlock | Interrupted)
            || error.raw_os_error() == Some(11002) {
            Self::Transport(message)
        } else {
            Self::Permanent(message)
        }
    }

    fn ssh(error: russh::Error, message: String) -> Self {
        use russh::Error::*;
        match error {
            IO(e) => Self::io(&e, message),
            HUP | Disconnect | ConnectionTimeout | KeepaliveTimeout | InactivityTimeout | SendError | RecvError | Elapsed(_) |
            ChannelOpenFailure(russh::ChannelOpenFailure::ConnectFailed) => Self::Transport(message),
            _ => Self::Permanent(message),
        }
    }
}

impl From<russh::Error> for SessionError {
    fn from(error: russh::Error) -> Self {
        let message = error.to_string();
        Self::ssh(error, message)
    }
}

impl From<String> for SessionError {
    fn from(message: String) -> Self { Self::Permanent(message) }
}

impl From<&str> for SessionError {
    fn from(message: &str) -> Self { Self::Permanent(message.to_owned()) }
}

pub type Resolver = fn(&str, u16) -> std::io::Result<Vec<std::net::SocketAddr>>;

pub(crate) async fn connect_tcp(host: &str, port: u16, resolve: Resolver) -> Result<tokio::net::TcpStream, SessionError> {
    let name = host.to_owned();
    let addresses = tokio::task::spawn_blocking(move || resolve(&name, port)).await.map_err(|e| SessionError::Transport(e.to_string()))?
        .map_err(|e| SessionError::io(&e, format!("cannot connect to {host}:{port}: {e}")))?;
    tokio::net::TcpStream::connect(addresses.as_slice()).await
        .map_err(|e| SessionError::io(&e, format!("cannot connect to {host}:{port}: {e}")))
}

pub type JumpProfiles = Arc<BTreeMap<String, (String, SshOptions)>>;

#[derive(Clone)]
pub struct Request {
    pub resolve: Resolver,
    pub profile_id: String,
    pub destination: String,
    pub cols: u16,
    pub rows: u16,
    pub profile: SshOptions,
    pub jump_profiles: JumpProfiles,
    pub env_term: Option<String>,
    pub cwd: Option<String>,
    pub clear_after_connect: bool,
    pub x11_display: String,
    pub ssh_dir: PathBuf,
    pub home: PathBuf,
    pub use_agent: bool,
    pub share: bool,
    pub secrets: Option<Arc<dyn crate::secrets::Secrets>>,
    pub remember: bool,
    pub forward_agent: bool,
    pub verify_host_keys: bool,
    pub windows_agent: WindowsAgent,
    pub agent_pipe: String,
    pub interactive_panel: bool,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            resolve: |host, port| std::net::ToSocketAddrs::to_socket_addrs(&(host, port)).map(Iterator::collect),
            profile_id: String::new(), destination: String::new(), cols: 80, rows: 24, profile: Default::default(), jump_profiles: Default::default(), env_term: None,
            cwd: None, clear_after_connect: true, x11_display: String::new(), ssh_dir: PathBuf::new(), home: PathBuf::new(),
            use_agent: false, share: false, secrets: None, remember: false, forward_agent: false,
            verify_host_keys: true, windows_agent: WindowsAgent::Auto, agent_pipe: String::new(), interactive_panel: false,
        }
    }
}

pub struct Connection {
    pub output: Receiver<Vec<u8>>,
    pub input: UnboundedSender<Input>,
    pub exit: Receiver<Option<u32>>,
    pub files: Receiver<crate::sftp::Reply>,
    pub events: Receiver<SshEvent>,
    pub shell_open: Arc<std::sync::atomic::AtomicBool>,
}

pub fn start(req: Request) -> Connection {
    start_with_error_formatter(req, str::to_owned)
}

pub fn start_with_error_formatter(req: Request, format_error: fn(&str) -> String) -> Connection {
    start_with_formatters(req, format_error, Diagnostic::english)
}

pub fn start_with_formatters(req: Request, format_error: fn(&str) -> String, diagnostic: fn(&Diagnostic) -> String) -> Connection {
    start_session(req, format_error, diagnostic, None)
}

pub type ProxyFactory = fn(&str) -> std::io::Result<std::process::Command>;

static SPAWN_LOCK: std::sync::OnceLock<fn(&mut dyn FnMut())> = std::sync::OnceLock::new();

pub fn set_spawn_lock(lock: fn(&mut dyn FnMut())) { let _ = SPAWN_LOCK.set(lock); }

fn spawn_locked(command: &mut tokio::process::Command) -> std::io::Result<tokio::process::Child> {
    let mut spawned = None;
    let mut run = || spawned = Some(command.spawn());
    match SPAWN_LOCK.get() {
        Some(lock) => lock(&mut run),
        None => run(),
    }
    spawned.unwrap_or_else(|| Err(std::io::Error::other("the process was not started")))
}

pub fn start_with_proxy_factory(req: Request, format_error: fn(&str) -> String, diagnostic: fn(&Diagnostic) -> String, factory: ProxyFactory) -> Connection {
    start_session(req, format_error, diagnostic, Some(factory))
}

fn start_session(req: Request, format_error: fn(&str) -> String, diagnostic: fn(&Diagnostic) -> String, factory: Option<ProxyFactory>) -> Connection {
    start_with_reads(req, format_error, diagnostic, factory).0
}

pub fn start_with_reads(req: Request, format_error: fn(&str) -> String, diagnostic: fn(&Diagnostic) -> String, factory: Option<ProxyFactory>) -> (Connection, crate::sftp::ReadClient) {
    start_session_io(req, format_error, diagnostic, factory, None)
}

pub use crate::output::OutputDrain;

pub fn start_with_notifications(req: Request, format_error: fn(&str) -> String, diagnostic: fn(&Diagnostic) -> String, factory: Option<ProxyFactory>) -> (Connection, crate::sftp::ReadClient, OutputDrain) {
    let drain = OutputDrain::default();
    let (connection, reads) = start_session_io(req, format_error, diagnostic, factory, Some(drain.0.clone()));
    (connection, reads, drain)
}

fn start_session_io(req: Request, format_error: fn(&str) -> String, diagnostic: fn(&Diagnostic) -> String, factory: Option<ProxyFactory>, flow: Option<Arc<crate::output::Flow>>) -> (Connection, crate::sftp::ReadClient) {
    let (out_tx, output) = crossbeam_channel::unbounded();
    let (input, mut commands) = tokio::sync::mpsc::unbounded_channel();
    let (relay, in_rx) = tokio::sync::mpsc::unbounded_channel();
    let (exit_tx, exit) = crossbeam_channel::bounded(1);
    let (files_tx, files) = crossbeam_channel::unbounded();
    let (event_tx, events) = crossbeam_channel::unbounded();
    let mut console = Console::new(out_tx, in_rx, (req.cols, req.rows)).with_error_formatter(format_error);
    console.diagnostic = diagnostic;
    console.flow = flow;
    let stop_shell = console.stop_shell.clone();
    let shell_open = console.shell_open.clone();
    console.proxy_factory = factory;
    let reads = crate::sftp::ReadClient::new(console.reads.clone());
    console.interactive = req.interactive_panel.then(|| event_tx.clone());
    console.forwards = Some(event_tx);
    match runtime() {
        Some(rt) => {
            rt.spawn(async move {
                let session = run(req, console, files_tx);
                tokio::pin!(session);
                let code = loop {
                    tokio::select! {
                        result = &mut session => break result,
                        command = commands.recv() => {
                            let command = command.unwrap_or(Input::Close);
                            let closing = matches!(command, Input::Close);
                            if closing { stop_shell.cancel(); }
                            if relay.send(command).is_err() { break session.await; }
                            if closing {
                                break tokio::time::timeout(Duration::from_millis(250), session).await.unwrap_or(Some(0));
                            }
                        }
                    }
                };
                let _ = exit_tx.send(code);
            });
        }
        None => {
            reads.0.close();
            console.error("cannot start the SSH client");
            let _ = exit_tx.send(Some(FAILED));
        }
    }
    (Connection { output, input, exit, files, events, shell_open }, reads)
}

fn runtime() -> Option<&'static tokio::runtime::Runtime> {
    static RUNTIME: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("aster-ssh")
                .enable_all()
                .build()
                .map_err(|e| tracing::error!("ssh runtime: {e}"))
                .ok()
        })
        .as_ref()
}

#[cfg(test)]
type ConnectGate = (crossbeam_channel::Sender<()>, tokio::sync::oneshot::Receiver<()>);

#[derive(Clone, Default)]
struct Incoming {
    ended: tokio::sync::watch::Sender<bool>,
    #[cfg(test)]
    gate: Arc<std::sync::Mutex<Option<ConnectGate>>>,
    openings: Arc<crate::incoming::Openings>,
    x11: crate::x11::Grants,
}

pub(super) struct Conn {
    handle: Option<Handle<Client>>,
    timeout: Duration,
    jump: Option<Arc<Conn>>,
    incoming: Incoming,
    forwards: LiveForwards,
    transfers: crate::sftp::Transfers,
}

pub(super) struct Tunnel(pub Weak<Conn>);

impl crate::forward::Opener for Tunnel {
    fn open(&self, host: String, port: u16) -> crate::forward::Opened {
        let conn = self.0.clone();
        Box::pin(async move {
            let conn = conn.upgrade().ok_or("the connection is closed")?;
            let handle = conn.handle.as_ref().ok_or("the connection is closed")?;
            let channel = conn.request(handle.channel_open_direct_tcpip(host, port as u32, "127.0.0.1", 0)).await.map_err(|e| e.to_string())?;
            Ok(Box::new(channel.into_stream()) as Box<dyn crate::forward::Stream>)
        })
    }
}

async fn start_forwards(conn: &Arc<Conn>, worker: &mut ForwardWorker, dest: &Destination, console: &Shared) {
    use crate::forward::Forward;
    for e in &dest.forward_errors {
        console.lock().await.warn(&format!("Ignored {e}"));
    }
    for forward in &dest.forwards {
        let ForwardStatus { forward, bound, .. } = worker.register(conn, forward.clone()).await;
        let console = console.lock().await;
        match (&forward, bound) {
            (Forward::Remote { bind, host, host_port, .. }, Ok(port)) => console.note(&format!("The server listens on {bind}:{port} and forwards to {host}:{host_port}")),
            (Forward::Remote { bind, port, .. }, Err(error)) => console.warn(&format!("The server refused to listen on {bind}:{port}: {error}")),
            (Forward::Local { bind, host, host_port, .. }, Ok(port)) => console.note(&format!("Forwarding {bind}:{port} to {host}:{host_port}")),
            (Forward::Dynamic { bind, .. }, Ok(port)) => console.note(&format!("SOCKS proxy on {bind}:{port}")),
            (_, Err(error)) => console.warn(&format!("Cannot forward {}: {error}", describe(&forward))),
        }
    }
    if !dest.forwards.is_empty() { worker.publish(); }
}

fn describe(forward: &crate::forward::Forward) -> String {
    use crate::forward::Forward;
    match forward {
        Forward::Local { bind, port, host, host_port } | Forward::Remote { bind, port, host, host_port } => format!("{bind}:{port} to {host}:{host_port}"),
        Forward::Dynamic { bind, port } => format!("SOCKS on {bind}:{port}"),
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.incoming.openings.close();
        let handle = self.handle.take();
        let jump = self.jump.take();
        if let Some(rt) = runtime() {
            rt.spawn(async move {
                if let Some(h) = handle {
                    let _ = tokio::time::timeout(Duration::from_secs(2), h.disconnect(Disconnect::ByApplication, "", "")).await;
                }
                drop(jump);
            });
        }
    }
}

impl Conn {
    fn new(handle: Handle<Client>, jump: Option<Arc<Self>>, incoming: Incoming, forwards: LiveForwards, timeout: Duration) -> Arc<Self> {
        Arc::new(Self { handle: Some(handle), jump, incoming, forwards, timeout, transfers: crate::sftp::transfer_slots() })
    }

    async fn request<T>(&self, future: impl Future<Output = Result<T, russh::Error>>) -> Result<T, russh::Error> {
        tokio::time::timeout(self.timeout, future).await.map_err(|_| russh::Error::ConnectionTimeout)?
    }

    pub(super) async fn request_remote_forward(&self, bind: &str, port: u16, host: &str, host_port: u16) -> Result<u32, String> {
        let handle = self.handle.as_ref().ok_or("the connection is closed")?;
        let got = self.request(handle.tcpip_forward(bind.to_owned(), u32::from(port))).await.map_err(|e| e.to_string())?;
        let bound = if port == 0 { got } else { u32::from(port) };
        self.incoming.openings.register(bind, bound, host, host_port);
        Ok(bound)
    }

    pub(super) async fn cancel_remote_forward(&self, bind: &str, port: u32) -> Result<(), String> {
        let handle = self.handle.as_ref().ok_or("the connection is closed")?;
        self.request(handle.cancel_tcpip_forward(bind.to_owned(), port)).await.map_err(|e| e.to_string())?;
        self.incoming.openings.remove(bind, port);
        Ok(())
    }

    pub(super) async fn open_session(&self) -> Result<russh::Channel<client::Msg>, russh::Error> {
        let handle = self.handle.as_ref().ok_or(russh::Error::Disconnect)?;
        self.request(handle.channel_open_session()).await
    }

    fn closed(&self) -> bool {
        self.handle.as_ref().is_none_or(|h| h.is_closed())
    }
}

#[derive(Default)]
struct Entry {
    conn: Weak<Conn>,
    gate: Arc<Mutex<()>>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct HopKey {
    host: String,
    port: u16,
    user: String,
    deferred_command: Option<(String, String)>,
    command: Option<String>,
    proxy_factory: Option<usize>,
    proxy: Option<SshProxy>,
    auth: SshAuth,
    ssh_dir: PathBuf,
    identities: Vec<PathBuf>,
    identities_only: bool,
    agent: AgentSource,
    verify_host_keys: bool,
    use_agent: bool,
    forward_agent: bool,
    forwards: Vec<crate::forward::Forward>,
    algorithms: aster_proto::ssh::Algorithms,
    keepalive_ms: u64,
    keepalive_count: usize,
    ready_timeout_ms: u64,
    skip_banner: bool,
    x11: bool,
}

type PoolKey = Vec<HopKey>;

fn pool() -> &'static std::sync::Mutex<HashMap<PoolKey, Entry>> {
    static POOL: OnceLock<std::sync::Mutex<HashMap<PoolKey, Entry>>> = OnceLock::new();
    POOL.get_or_init(Default::default)
}

fn hop_key(dest: &Destination, req: &Request, factory: Option<ProxyFactory>) -> HopKey {
    let deferred_command = dest.proxy_command.as_ref().filter(|_| dest.user.trim().is_empty()).map(|cmd| (dest.name.clone(), cmd.clone()));
    HopKey {
        host: dest.host.clone(), port: dest.port, user: dest.user.clone(),
        deferred_command, command: dest.proxy_command_line(), proxy_factory: factory.map(|f| f as usize), ssh_dir: req.ssh_dir.clone(),
        proxy: dest.proxy.clone().filter(|p| !matches!(p, SshProxy::Jump { .. })), auth: dest.auth,
        identities: dest.identities(&req.home), identities_only: dest.identities_only, agent: AgentSource::new(dest, req), use_agent: req.use_agent, verify_host_keys: req.verify_host_keys,
        forward_agent: forwards_agent(dest, req), forwards: dest.forwards.clone(), algorithms: dest.algorithms.clone(),
        keepalive_ms: dest.keepalive_ms, keepalive_count: dest.keepalive_count, ready_timeout_ms: dest.ready_timeout_ms, skip_banner: dest.skip_banner, x11: dest.x11,
    }
}

fn pooled(key: &[HopKey]) -> Option<Arc<Conn>> {
    pool().lock().ok()?.get(key)?.conn.upgrade()
}

async fn connection(dest: Destination, req: &Request, console: &Shared) -> Result<(Arc<Conn>, Option<PoolKey>), SessionError> {
    let (factory, diagnostic) = {
        let c = console.lock().await;
        (c.proxy_factory, c.diagnostic)
    };
    dest.checked_proxy_command()?;
    let jumps = crate::route::jumps(&dest, req, diagnostic).await?;
    let route = jumps.iter().chain(std::iter::once(&dest));
    if !route.clone().all(|hop| hop.reuse_session.unwrap_or(req.share)) {
        return Ok((open(dest, req, console, factory, &jumps, None, true).await?, None));
    }
    let key: PoolKey = route.map(|hop| hop_key(hop, req, factory)).collect();
    let gate = {
        let mut pool = pool().lock().map_err(|_| "connection pool is broken")?;
        pool.retain(|_, entry| entry.conn.strong_count() > 0 || Arc::strong_count(&entry.gate) > 1);
        pool.entry(key.clone()).or_default().gate.clone()
    };
    let _turn = gate.lock().await;
    if let Some(conn) = pooled(&key) {
        if !conn.closed() {
            return Ok((conn, Some(key)));
        }
    }
    let conn = open(dest, req, console, factory, &jumps, Some(&key), true).await?;
    if let Ok(mut p) = pool().lock() {
        p.entry(key).or_default().conn = Arc::downgrade(&conn);
    }
    Ok((conn, None))
}

type Shared = Arc<Mutex<Console>>;

async fn run(req: Request, console: Console, files: crossbeam_channel::Sender<crate::sftp::Reply>) -> Option<u32> {
    let console = Arc::new(Mutex::new(console));
    match session(&req, &console, files).await {
        Ok(code) => code,
        Err(e) => {
            let c = console.lock().await;
            if !c.closed || req.profile.remote_session == Some(true) {
                if e.message().is_empty() { c.error(&(c.diagnostic)(&Diagnostic::Cancelled)); }
                else { c.error(e.message()); }
            }
            e.exit(req.profile.remote_session == Some(true))
        }
    }
}

async fn context_destination(spec: &str, req: &Request, profile: &SshOptions, console: &Shared) -> Result<Destination, String> {
    let (spec, dir, home, term, profile) = (spec.to_owned(), req.ssh_dir.clone(), req.home.clone(), req.env_term.clone(), profile.clone());
    let mut dest = crate::file_work::run(move || destination::try_resolve_file(&spec, &dir, &home, term.as_deref().unwrap_or("xterm-256color"), &profile)
        .map_err(|e| format!("{}: {e}", dir.join("config").display()))).await??;
    prompt_login(&mut dest, console).await?;
    Ok(dest)
}

async fn prompt_login(dest: &mut Destination, console: &Shared) -> Result<(), String> {
    while dest.user.trim().is_empty() {
        dest.user = console.lock().await.ask("Login as: ", true).await.ok_or_else(String::new)?.trim().to_owned();
    }
    Ok(())
}

async fn session(req: &Request, console: &Shared, replies: crossbeam_channel::Sender<crate::sftp::Reply>) -> Result<Option<u32>, SessionError> {
    let reads = console.lock().await.reads.clone();
    let _read_session = crate::sftp_reads::Session(reads.clone(), replies.clone());
    let dest = context_destination(&req.destination, req, &req.profile, console).await?;
    let (mut conn, shared) = connection(dest.clone(), req, console).await?;
    let dest = &dest;
    let mut channel = match conn.open_session().await {
        Ok(c) => c,
        Err(_) if shared.is_some() => {
            if let Ok(mut p) = pool().lock() {
                if let Some(entry) = shared.as_ref().and_then(|key| p.get_mut(key)) {
                    if entry.conn.ptr_eq(&Arc::downgrade(&conn)) {
                        entry.conn = Weak::new();
                    }
                }
            }
            (conn, _) = connection(dest.clone(), req, console).await?;
            conn.open_session().await?
        }
        Err(e) => return Err(e.into()),
    };
    if req.profile.files_only == Some(true) {
        let mut files = FileChannel::new(&conn, replies.clone(), reads);
        files.attach(start_files(channel, replies, &conn).await?);
        return files_session(&conn, &mut *console.lock().await, files, &dest.host).await;
    }
    let mut forwards = conn.forwards.statuses.clone();
    let _x11 = if dest.x11 {
        request_x11(&mut channel, &conn.incoming.x11, req, dest.reply_limit(), console).await?
    } else {
        None
    };
    let (mut rx, tx) = channel.split();
    let (cols, rows) = console.lock().await.size;
    tx.request_pty(false, &dest.term, cols as u32, rows as u32, 0, 0, &[]).await?;
    let local = std::env::vars_os().filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)));
    for (name, value) in dest.environment(local) { tx.set_env(false, name, value).await?; }
    if forwards_agent(dest, req) {
        let _ = tx.agent_forward(false).await;
    }
    let persistent = req.profile.remote_session == Some(true);
    let command = if persistent { Some(aster_proto::ssh::remote_session_command(&req.profile_id)) } else { login_shell_in(req.cwd.as_deref()) };
    let remembered = !persistent && command.is_some();
    if let Some(command) = command {
        tx.exec(true, command).await
    } else {
        tx.request_shell(true).await
    }?;
    let mut code = None;
    let mut greeting = Vec::new();
    let mut greeted = None;
    let mut sent_input = false;
    let mut refused = false;
    let mut files = FileChannel::new(&conn, replies.clone(), reads.clone());
    let mut sending = std::pin::pin!(None);
    let mut con = console.lock().await;
    let sink = con.sink();
    let flow = con.flow.clone();
    #[cfg(test)]
    let io = con.io.clone();
    let mut delivering = std::pin::pin!(None);
    let hooks = con.forwards.clone().map(|events| crate::remote_shell::worker(conn.clone(), events, con.stop_shell.clone()));
    #[cfg(test)]
    if let Some(worker) = &hooks { *io.hook_queue.lock().unwrap() = Some(worker.queue()); }
    let mut clear = req.clear_after_connect;
    let mut connecting = true;
    let mut ready = |con: &mut Console| {
        if std::mem::take(&mut connecting) {
            if let Some(events) = &con.forwards { let _ = events.send(SshEvent::ConnectedHost(dest.host.clone())); }
        }
        if std::mem::take(&mut clear) { con.write(b"\x1b[H\x1b[2J".to_vec()); }
    };
    con.forward_status(forwards.borrow_and_update().clone());
    let mut writes = std::collections::VecDeque::new();
    con.shell_open.store(true, std::sync::atomic::Ordering::Release);
    loop {
        if sending.is_none() {
            if let Some(command) = writes.pop_front() {
                #[cfg(test)]
                let io = io.clone();
                let writer = &tx;
                sending.set(Some(async move {
                    #[cfg(test)]
                    if io.stalled.load(std::sync::atomic::Ordering::SeqCst) {
                        io.pause.notify_one();
                        io.resume.notified().await;
                        if io.stalled.load(std::sync::atomic::Ordering::SeqCst) {
                            if let Input::Transfer(_, receipt) = command { receipt.complete(Err(std::io::ErrorKind::BrokenPipe)); }
                            return None;
                        }
                    }
                    match command {
                        Input::Data(bytes) => {
                            let nonempty = !bytes.is_empty();
                            writer.data_bytes(bytes).await.ok().map(|_| nonempty)
                        }
                        Input::Transfer(bytes, receipt) => {
                            if receipt.cancelled() {
                                receipt.complete(Err(std::io::ErrorKind::Interrupted));
                                return Some(false);
                            }
                            let nonempty = !bytes.is_empty();
                            let ok = writer.data_bytes(bytes).await.is_ok();
                            receipt.complete(if ok { Ok(()) } else { Err(std::io::ErrorKind::BrokenPipe) });
                            ok.then_some(nonempty)
                        }
                        Input::Resize(c, r) => {
                            let _ = writer.window_change(c as u32, r as u32, 0, 0).await;
                            Some(false)
                        }
                        _ => unreachable!(),
                    }
                }));
            } else if writes.capacity() > 64 {
                writes.shrink_to_fit();
            }
        }
        tokio::select! {
            Ok(()) = forwards.changed() => con.forward_status(forwards.borrow_and_update().clone()),
            result = in_flight(delivering.as_mut()) => {
                delivering.set(None);
                let delivered: bool = result;
                if !delivered { break; }
            }
            msg = rx.wait(), if delivering.is_none() => match msg {
                Some(ChannelMsg::Failure) => {
                    refused = true;
                    break;
                }
                Some(ChannelMsg::Success) => ready(&mut con),
                Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                    ready(&mut con);
                    greeted.get_or_insert_with(std::time::Instant::now);
                    let take = data.len().min(8192 - greeting.len());
                    greeting.extend_from_slice(&data[..take]);
                    #[cfg(test)]
                    if sink.len() >= 64 { io.full.notify_one(); }
                    let out = &sink;
                    let flow = flow.as_deref();
                    delivering.set(Some(async move { deliver(out, &data, flow).await }));
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                Some(ChannelMsg::ExitSignal { .. }) if !persistent => code = code.or(Some(FAILED)),
                Some(ChannelMsg::Close) | None => break,
                Some(_) => {}
            },
            result = in_flight(sending.as_mut()) => {
                sending.set(None);
                if let Some(sent) = result {
                    sent_input |= sent;
                } else {
                    writes.clear();
                    drop(hooks);
                    #[cfg(test)]
                    io.failed.notify_one();
                    while delivering.is_some() {
                        tokio::select! {
                            _ = in_flight(delivering.as_mut()) => break,
                            input = con.next() => match input {
                                Some(Input::Close) | None => return Ok(Some(0)),
                                Some(Input::Sftp(request)) => { let _ = replies.send(request.failure("connection closed".into())); }
                                _ => {}
                            }
                        }
                    }
                    return Ok(code.or((!persistent).then_some(FAILED)));
                }
            }
            _ = files.changed() => {}
            _ = reads.wake.notified() => files.dispatch(),
            input = con.next() => match input {
                Some(command @ (Input::Data(_) | Input::Transfer(..) | Input::Resize(..))) => {
                    #[cfg(test)]
                    if sending.is_some() { io.queued.notify_one(); }
                    writes.push_back(command);
                }
                Some(Input::RemoteShell(command)) => {
                    if hooks.as_ref().is_none_or(|worker| worker.try_send(command).is_err()) {
                        if let Some(events) = &con.forwards { let _ = events.send(SshEvent::RemoteShell(aster_proto::remote_shell::Report::Error(aster_proto::remote_shell::Error::Unavailable))); }
                    }
                }
                Some(Input::Typed(typed)) => typed.reach_shell(),
                Some(Input::Sftp(request)) => files.submit(request),
                Some(Input::Interactive(_) | Input::HostKey(_)) => {}
                Some(Input::Forward(command)) => { let _ = conn.forwards.commands.send(command); }
                Some(Input::Close) | None => {
                    sending.set(None);
                    writes.clear();
                    drop(hooks);
                    #[cfg(test)]
                    if io.hold_close.load(std::sync::atomic::Ordering::SeqCst) {
                        io.closing.notify_one();
                        io.resume.notified().await;
                    }
                    let _ = tx.close().await;
                    return Ok(Some(0));
                }
            },
        }
    }
    sending.set(None);
    drop(writes);
    drop(hooks);
    if refused || greeted.is_some_and(|start| start.elapsed() <= Duration::from_secs(5)) && files_only_notice(&greeting, sent_input) {
        let _ = tx.close().await;
        files.ready().await.map_err(|error| {
            let reason = if remembered { "The server refused to start the remote shell in the remembered folder." } else { "The server refused to start the remote shell." };
            format!("{reason} {error}")
        })?;
        return files_session(&conn, &mut con, files, &dest.host).await;
    }
    Ok(if persistent || code.is_some() || conn.closed() { code } else { Some(0) })
}

async fn deliver(out: &crossbeam_channel::Sender<Vec<u8>>, data: &[u8], flow: Option<&crate::output::Flow>) -> bool {
    for chunk in data.chunks(32 * 1024) {
        if let Some(flow) = flow {
            if !flow.ready(out).await { return false; }
        } else {
            let mut delay = 1;
            while out.len() >= 64 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                delay = (delay * 2).min(16);
            }
        }
        if out.send(chunk.to_vec()).is_err() { return false; }
    }
    true
}

async fn in_flight<F: Future>(slot: Pin<&mut Option<F>>) -> F::Output {
    match slot.as_pin_mut() {
        Some(job) => job.await,
        None => std::future::pending().await,
    }
}

fn files_only_notice(greeting: &[u8], sent_input: bool) -> bool {
    let lower = String::from_utf8_lossy(greeting).to_ascii_lowercase();
    let mut lines = lower.lines().map(str::trim).filter(|line| !line.is_empty());
    if lines.clone().next_back().is_some_and(|text| text.trim_end_matches('.') == "this service allows sftp connections only") {
        return true;
    }
    !sent_input && lines.next().is_some_and(|text| {
        text.contains("allows sftp connections only") || text.contains("only sftp connections") ||
            text.contains("only allows sftp") || text.starts_with("sftp only") || text.starts_with("sftp-only")
    })
}

struct SessionFiles(crate::sftp::Files, tokio::sync::oneshot::Receiver<()>);

impl Drop for SessionFiles {
    fn drop(&mut self) { self.0.retire(); }
}

async fn files_session(conn: &Conn, con: &mut Console, mut files: FileChannel<'_>, host: &str) -> Result<Option<u32>, SessionError> {
    let mut forwards = conn.forwards.statuses.clone();
    if let Some(events) = &con.forwards { let _ = events.send(SshEvent::FilesOnly(host.to_owned())); }
    let reads = con.reads.clone();
    let mut ended = conn.incoming.ended.subscribe();
    con.forward_status(forwards.borrow_and_update().clone());
    let code = loop {
        tokio::select! {
            _ = ended.wait_for(|closed| *closed) => break None,
            _ = files.changed() => {}
            _ = reads.wake.notified() => files.dispatch(),
            Ok(()) = forwards.changed() => con.forward_status(forwards.borrow_and_update().clone()),
            input = con.next() => match input {
                Some(Input::Sftp(request)) => files.submit(request),
                Some(Input::Forward(command)) => { let _ = conn.forwards.commands.send(command); }
                Some(Input::Close) | None => break Some(0),
                Some(Input::RemoteShell(_)) => {
                    if let Some(events) = &con.forwards { let _ = events.send(SshEvent::RemoteShell(aster_proto::remote_shell::Report::Error(aster_proto::remote_shell::Error::Unavailable))); }
                }
                Some(_) => {}
            }
        }
    };
    Ok(code)
}

async fn request_x11(channel: &mut russh::Channel<client::Msg>, grants: &crate::x11::Grants, req: &Request, timeout: Duration, console: &Shared) -> Result<Option<Arc<crate::x11::X11>>, SessionError> {
    let (display, home) = (req.x11_display.clone(), req.home.clone());
    let grant = match crate::file_work::run(move || crate::x11::X11::prepare(&display, &home)).await? {
        Ok(grant) => Arc::new(grant),
        Err(e) => {
            console.lock().await.warn(&format!("Cannot forward X11: {e}"));
            return Ok(None);
        }
    };
    grants.register(&grant);
    channel.request_x11(true, false, "MIT-MAGIC-COOKIE-1", grant.cookie_hex(), grant.screen()).await?;
    let diagnostic = console.lock().await.diagnostic;
    let reply = async {
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => return Ok(true),
                Some(ChannelMsg::Failure) => return Ok(false),
                Some(ChannelMsg::Close) | None => return Err(Diagnostic::X11Closed),
                _ => {}
            }
        }
    };
    if tokio::time::timeout(timeout, reply).await.map_err(|_| Diagnostic::X11Timeout).and_then(|r| r).map_err(|e| SessionError::Transport(diagnostic(&e)))? {
        console.lock().await.note(&diagnostic(&Diagnostic::X11Enabled));
        Ok(Some(grant))
    } else {
        console.lock().await.warn(&diagnostic(&Diagnostic::X11Refused));
        Ok(None)
    }
}

async fn open_files(conn: &Conn, replies: crossbeam_channel::Sender<crate::sftp::Reply>) -> Result<SessionFiles, String> {
    let channel = conn.open_session().await.map_err(|e| format!("cannot open a file channel: {e}"))?;
    start_files(channel, replies, conn).await
}

async fn start_files(channel: russh::Channel<client::Msg>, replies: crossbeam_channel::Sender<crate::sftp::Reply>, conn: &Conn) -> Result<SessionFiles, String> {
    let open = async {
        channel.request_subsystem(true, "sftp").await.map_err(|e| format!("the server has no SFTP: {e}"))?;
        let (stream, ended) = sftp_channel::Stream::monitor(channel.into_stream());
        let session = russh_sftp::client::SftpSession::new_with_config(stream, crate::sftp::protocol()).await.map_err(|e| format!("SFTP failed to start: {e}"))?;
        Ok::<_, String>((session, ended))
    };
    let (session, ended) = tokio::time::timeout(conn.timeout, open).await.map_err(|_| "SFTP startup timed out")??;
    Ok(SessionFiles(crate::sftp::Files::with_slots(session, replies, conn.transfers.clone()), ended))
}

fn open<'a>(dest: Destination, req: &'a Request, console: &'a Shared, factory: Option<ProxyFactory>, jumps: &'a [Destination], key: Option<&'a [HopKey]>, primary: bool) -> Pin<Box<dyn Future<Output = Result<Arc<Conn>, SessionError>> + Send + 'a>> {
    Box::pin(async move {
        let diagnostic = console.lock().await.diagnostic;
        let (preferred, warnings) = crate::algorithms::preferred(&dest.algorithms);
        for warning in warnings {
            console.lock().await.warn(&diagnostic(&warning));
        }
        let config = Arc::new(client::Config {
            preferred: preferred.map_err(|e| diagnostic(&e))?,
            keepalive_interval: (dest.keepalive_ms != 0).then(|| Duration::from_millis(dest.keepalive_ms)),
            keepalive_max: dest.keepalive_count,
            nodelay: true,
            ..Default::default()
        });
        let jump = if let Some((via, prefix)) = jumps.split_last() {
            if let Some(SshProxy::Jump { profile }) = &dest.proxy {
                console.lock().await.note(&format!("Connecting to {} through SSH profile {profile}", dest.host));
            } else {
                console.lock().await.note(&format!("Connecting to {} through jump host {}", dest.host, via.name));
            }
            let prefix_key = key.map(|route| &route[..jumps.len()]);
            let mut via = via.clone();
            let prompted = via.user.trim().is_empty();
            prompt_login(&mut via, console).await?;
            via.checked_proxy_command()?;
            let cached = if prompted {
                prefix_key.and_then(|route| {
                    let mut resolved = route.to_vec();
                    resolved[prefix.len()] = hop_key(&via, req, factory);
                    pooled(&resolved)
                })
            } else { prefix_key.and_then(pooled) };
            Some(match cached {
                Some(conn) if !conn.closed() => conn,
                _ => open(via, req, console, factory, prefix, prefix_key, false).await?,
            })
        } else { None };
        let (confirmed, pending) = tokio::sync::oneshot::channel();
        let mut handler = Client::new(&dest, req, console.clone(), pending).await;
        let incoming = handler.incoming.clone();
        let asking = handler.asking.subscribe();
        let handshake = async {
            let stream: Box<dyn crate::forward::Stream> = if let Some(jump) = &jump {
                let jump = jump.handle.as_ref().ok_or(russh::Error::Disconnect)?;
                let channel = jump.channel_open_direct_tcpip(dest.host.clone(), dest.port as u32, "127.0.0.1", 0).await
                    .map_err(|e| { let message = format!("{}:{} is not reachable through the jump host: {e}", dest.host, dest.port); SessionError::ssh(e, message) })?;
                Box::new(channel.into_stream())
            } else if let Some(command) = dest.checked_proxy_command()? {
                console.lock().await.note(&format!("Connecting to {} through a proxy command", dest.host));
                Box::new(proxy_stream(&command, factory, &mut handler)?)
            } else if let Some(proxy @ (SshProxy::Socks { .. } | SshProxy::Http { .. })) = &dest.proxy {
                Box::new(crate::proxy::connect(proxy, &dest.host, dest.port, req.resolve).await?)
            } else {
                Box::new(connect_tcp(&dest.host, dest.port, req.resolve).await?)
            };
            connect(config, stream, handler, &dest, diagnostic).await
        };
        let mut handle = tokio::select! {
            biased;
            result = handshake => result?,
            () = handshake_deadline(dest.handshake_limit(), asking) => {
                return Err(SessionError::Transport(format!("SSH handshake with {}:{} timed out after {} ms", dest.host, dest.port, dest.ready_timeout_ms)));
            }
        };
        let _ = confirmed.send(());
        let auth = authenticate(&mut handle, &dest, req, console).await;
        console.lock().await.finish_interactive();
        auth?;
        let (forwards, mut worker) = ForwardWorker::new();
        let conn = Conn::new(handle, jump, incoming, forwards, dest.reply_limit());
        if primary {
            start_forwards(&conn, &mut worker, &dest, console).await;
        }
        tokio::spawn(worker.run(Arc::downgrade(&conn)));
        Ok(conn)
    })
}

async fn handshake_deadline(limit: Option<Duration>, mut asking: tokio::sync::watch::Receiver<bool>) {
    let Some(mut left) = limit else { return std::future::pending().await };
    loop {
        let started = tokio::time::Instant::now();
        tokio::select! {
            () = tokio::time::sleep(left) => return,
            Ok(_) = asking.wait_for(|asking| *asking) => {}
        }
        left = left.saturating_sub(started.elapsed());
        let _ = asking.wait_for(|asking| !asking).await;
    }
}

async fn connect<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(config: Arc<client::Config>, stream: S, handler: Client, dest: &Destination, diagnostic: fn(&Diagnostic) -> String) -> Result<Handle<Client>, SessionError> {
    let (ready, pending) = tokio::sync::oneshot::channel();
    let stream = HandshakeStream { stream: Some(stream), pending: Some(pending) };
    let handle = client::connect_stream(config, stream, handler).await.map_err(|e| {
        if matches!(e, russh::Error::UnknownKey) { return SessionError::Permanent(diagnostic(&Diagnostic::HostKeyRejected)); }
        let message = format!("SSH handshake with {} failed: {e}", dest.host);
        SessionError::ssh(e, message)
    })?;
    let _ = ready.send(());
    Ok(handle)
}

struct HandshakeStream<S> {
    stream: Option<S>,
    pending: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl<S> HandshakeStream<S> {
    fn transport(&mut self, cx: &mut TaskContext<'_>) -> std::io::Result<&mut S> {
        if let Some(pending) = &mut self.pending {
            if let Poll::Ready(ready) = Pin::new(pending).poll(cx) {
                self.pending = None;
                if ready.is_err() {
                    self.stream = None;
                }
            }
        }
        self.stream.as_mut().ok_or_else(|| std::io::ErrorKind::TimedOut.into())
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for HandshakeStream<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>, buf: &mut tokio::io::ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(self.transport(cx)?).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for HandshakeStream<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(self.transport(cx)?).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(self.transport(cx)?).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(self.transport(cx)?).poll_shutdown(cx)
    }
}

fn default_proxy(command: &str) -> tokio::process::Command {
    #[cfg(windows)]
    let cmd = {
        let mut c = tokio::process::Command::new("cmd.exe");
        c.arg("/C").arg(command).creation_flags(0x0800_0000);
        c
    };
    #[cfg(not(windows))]
    let cmd = {
        let mut c = tokio::process::Command::new("sh");
        c.arg("-c").arg(command);
        c
    };
    cmd
}

fn proxy_stream(command: &str, factory: Option<ProxyFactory>, handler: &mut Client) -> Result<tokio::io::Join<tokio::process::ChildStdout, tokio::process::ChildStdin>, String> {
    let mut cmd = match factory {
        Some(prepare) => prepare(command).map(tokio::process::Command::from).map_err(|e| format!("cannot run the proxy command: {e}"))?,
        None => default_proxy(command),
    };
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    let mut child = spawn_locked(&mut cmd).map_err(|e| format!("cannot run the proxy command: {e}"))?;
    let stdin = child.stdin.take().ok_or("proxy command has no input")?;
    let stdout = child.stdout.take().ok_or("proxy command has no output")?;
    handler.proxy_process = Some(child);
    Ok(tokio::io::join(stdout, stdin))
}

pub struct Client {
    incoming: Incoming,
    asking: tokio::sync::watch::Sender<bool>,
    agent: Option<AgentSource>,
    console: Weak<Mutex<Console>>,
    banner: crate::console::Banners,
    host: String,
    port: u16,
    known_hosts: PathBuf,
    verify_host_keys: bool,
    accepted: Option<PublicKey>,
    pending: Option<tokio::sync::oneshot::Receiver<()>>,
    proxy_process: Option<tokio::process::Child>,
}

impl Drop for Client {
    fn drop(&mut self) { self.incoming.ended.send_replace(true); }
}

impl Client {
    async fn new(dest: &Destination, req: &Request, console: Shared, pending: tokio::sync::oneshot::Receiver<()>) -> Self {
        let banner = crate::console::Banners::new(&console.lock().await.out, dest.skip_banner);
        Self { banner, incoming: Incoming::default(), asking: Default::default(), agent: forwards_agent(dest, req).then(|| AgentSource::new(dest, req)), console: Arc::downgrade(&console), host: dest.host.clone(), port: dest.port, known_hosts: req.ssh_dir.join("known_hosts"), verify_host_keys: req.verify_host_keys, accepted: None, pending: Some(pending), proxy_process: None }
    }

    fn label(&self) -> String {
        if self.port == 22 {
            self.host.clone()
        } else {
            format!("[{}]:{}", self.host, self.port)
        }
    }
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn server_channel_open_x11(&mut self, channel: russh::Channel<client::Msg>, _from: &str, _port: u32, reply: client::ChannelOpenHandle, _session: &mut client::Session) -> Result<(), Self::Error> {
        let grants = self.incoming.x11.clone();
        if grants.active() {
            reply.accept().await;
            tokio::spawn(async move {
                if let Err(e) = grants.relay(channel.into_stream()).await {
                    tracing::warn!("X11 forwarding: {e}");
                }
            });
        }
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(&mut self, channel: russh::Channel<client::Msg>, address: &str, port: u32, _from: &str, _from_port: u32, reply: client::ChannelOpenHandle, _session: &mut client::Session) -> Result<(), Self::Error> {
        let Some((host, host_port, route)) = self.incoming.openings.target(address, port) else { return Ok(()) };
        #[cfg(test)]
        let gate = self.incoming.gate.lock().unwrap().take();
        self.incoming.openings.relay(channel, reply, Some(route), |_| async move {
            #[cfg(test)]
            if let Some((started, wait)) = gate {
                let _ = started.send(());
                let _ = wait.await;
            }
            tokio::net::TcpStream::connect((host, host_port)).await
        });
        Ok(())
    }

    async fn server_channel_open_agent_forward(&mut self, channel: russh::Channel<client::Msg>, reply: client::ChannelOpenHandle, _session: &mut client::Session) -> Result<(), Self::Error> {
        let Some(source) = self.agent.clone() else { return Ok(()) };
        self.incoming.openings.relay(channel, reply, None, |slot| async move { local_agent(&source, slot).await });
        Ok(())
    }

    async fn auth_banner(&mut self, banner: &str, _session: &mut client::Session) -> Result<(), Self::Error> {
        self.banner.show(banner);
        Ok(())
    }

    async fn check_server_key(&mut self, key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        if !self.verify_host_keys { return Ok(true); }
        let console = self.console.upgrade();
        let russh::keys::PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            if let Some(Ok(c)) = console.as_ref().map(|c| c.try_lock()) {
                c.error(&format!("{} presented a host certificate; only plain host keys are supported.", self.label()));
            }
            return Ok(false);
        };
        if self.accepted.as_ref() == Some(key) {
            return Ok(true);
        }
        let fingerprint = key.fingerprint(HashAlg::Sha256);
        let (host, port, public, path) = (self.host.clone(), self.port, key.clone(), self.known_hosts.clone());
        let checked = crate::file_work::run(move || crate::known_hosts::check(&host, port, &public, &path)).await.map_err(std::io::Error::other)?;
        let mut other_key = None;
        let (changed_line, snapshot) = match checked {
            Ok(Known::Trusted) => {
                self.accepted = Some(key.clone());
                return Ok(true);
            }
            Ok(Known::Unknown) => (None, None),
            Ok(Known::OtherType { line, algorithm }) => {
                other_key = Some(crate::console::StoredHostKey { algorithm, line });
                (None, None)
            }
            Ok(Known::Revoked { line }) => {
                if let Some(Ok(c)) = console.as_ref().map(|c| c.try_lock()) {
                    c.error(&format!(
                        "The host key of {} is marked as revoked on line {line} of {}. The connection was refused.\nThe {} key fingerprint is {fingerprint}.",
                        self.label(),
                        self.known_hosts.display(),
                        key.algorithm()
                    ));
                }
                return Ok(false);
            }
            Ok(Known::Changed { line, snapshot }) => (Some(line), Some(snapshot)),
            Err(e) => {
                if let Some(Ok(c)) = console.as_ref().map(|c| c.try_lock()) {
                    c.error(&format!("Cannot check the host key of {}: {e}", self.label()));
                }
                return Ok(false);
            }
        };
        let Some(Ok(mut c)) = console.as_ref().map(|c| c.try_lock()) else { return Ok(false) };
        self.asking.send_replace(true);
        let decision = if c.has_panel() {
            let prompt = self.host_key_prompt(key, &fingerprint, changed_line, other_key);
            let id = prompt.id;
            c.show_host_key(prompt);
            loop {
                let decision = if let Some(pending) = &mut self.pending {
                    tokio::select! {
                        biased;
                        ready = pending => {
                            ready.map_err(|_| russh::Error::ConnectionTimeout)?;
                            self.pending = None;
                            continue;
                        }
                        decision = c.host_key_answer(id) => decision,
                    }
                } else { c.host_key_answer(id).await };
                break decision;
            }
        } else if let Some(line) = changed_line {
            c.warn(&format!(
                "WARNING: the host key of {} has changed.\nSomeone could be intercepting the connection, or the host key was replaced.\nThe {} key fingerprint is {fingerprint}.\nThe stored key is on line {line} of {}.\nRemove that line to connect anyway.",
                self.label(),
                key.algorithm(),
                self.known_hosts.display()
            ));
            return Ok(false);
        } else {
            c.warn(&format!(
                "The authenticity of host '{}' can't be established.\n{} key fingerprint is {fingerprint}.",
                self.label(),
                key.algorithm()
            ));
            if let Some(stored) = other_key {
                c.warn(&format!(
                    "The list of known hosts has a {} key for this host, but the server offered a key of another type.\nSomeone could be intercepting the connection, or the host key was replaced.\nThe stored key is on line {} of {}.",
                    stored.algorithm,
                    stored.line,
                    self.known_hosts.display()
                ));
            }
            self.typed_host_key_answer(&mut c).await?
        };
        self.asking.send_replace(false);
        if !decision.accepts() {
            return Ok(false);
        }
        if decision.remembers() {
            drop(c);
            let (host, port, public, path) = (self.host.clone(), self.port, key.clone(), self.known_hosts.clone());
            let saved = crate::file_work::run(move || {
                if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
                if let Some(snapshot) = snapshot {
                    crate::known_hosts::replace(&host, port, &public, &path, &snapshot)
                } else {
                    crate::known_hosts::learn(&host, port, &public, &path)
                }
            }).await.map_err(std::io::Error::other)?;
            let Some(Ok(c)) = console.as_ref().map(|c| c.try_lock()) else { return Ok(false) };
            match saved {
                Ok(()) if changed_line.is_some() => c.note(&format!("Replaced the stored host key of '{}' in the list of known hosts.", self.label())),
                Ok(()) => c.note(&format!("Permanently added '{}' to the list of known hosts.", self.label())),
                Err(e) => c.warn(&format!("Could not save the host key: {e}")),
            }
        }
        self.accepted = Some(key.clone());
        Ok(true)
    }
}

impl Client {
    fn host_key_prompt(&self, key: &PublicKey, fingerprint: &impl std::fmt::Display, changed_line: Option<usize>, other_key: Option<crate::console::StoredHostKey>) -> crate::console::HostKeyPrompt {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        crate::console::HostKeyPrompt {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            host: self.label(),
            algorithm: key.algorithm().to_string(),
            fingerprint: fingerprint.to_string(),
            known_hosts: self.known_hosts.display().to_string(),
            changed_line,
            other_key,
        }
    }

    async fn typed_host_key_answer(&mut self, c: &mut Console) -> Result<crate::console::HostKeyDecision, russh::Error> {
        loop {
            let prompt = "Are you sure you want to continue connecting (yes/no)? ";
            c.forget_typed_ahead();
            let answer = if let Some(pending) = &mut self.pending {
                tokio::select! {
                    biased;
                    ready = pending => {
                        ready.map_err(|_| russh::Error::ConnectionTimeout)?;
                        self.pending = None;
                        continue;
                    }
                    answer = c.ask(prompt, true) => answer,
                }
            } else { c.ask(prompt, true).await };
            match typed_host_key_decision(answer.as_deref()) {
                Some(decision) => return Ok(decision),
                None => continue,
            }
        }
    }
}

fn typed_host_key_decision(answer: Option<&str>) -> Option<crate::console::HostKeyDecision> {
    use crate::console::HostKeyDecision;
    match answer.map(|a| a.trim().to_ascii_lowercase()).as_deref() {
        Some("yes") => Some(HostKeyDecision::Trust),
        Some("no") | None => Some(HostKeyDecision::Cancel),
        Some(_) => None,
    }
}

fn note(r: &AuthResult, methods: &mut Option<MethodSet>) -> bool {
    match r {
        AuthResult::Success => true,
        AuthResult::Failure { remaining_methods, .. } => {
            *methods = Some(remaining_methods.clone());
            false
        }
    }
}

fn allows(methods: &Option<MethodSet>, kind: MethodKind) -> bool {
    methods.as_ref().is_none_or(|m| m.contains(&kind))
}

async fn with_secrets<T: Send + 'static>(req: &Request, action: impl FnOnce(&dyn crate::secrets::Secrets) -> T + Send + 'static) -> Option<T> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
    let secrets = req.secrets.clone()?;
    let permit = SLOTS.acquire().await.ok()?;
    let (reply, result) = tokio::sync::oneshot::channel();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if !reply.is_closed() { let _ = reply.send(action(secrets.as_ref())); }
    });
    result.await.map_err(|_| tracing::error!("SSH secret worker stopped")).ok()
}

async fn panel_response<F: Future>(console: &Shared, response: F) -> Option<F::Output> {
    let mut con = console.lock().await;
    if !con.has_panel() {
        drop(con);
        return Some(response.await);
    }
    if con.closed { return None; }
    let mut input = con.input.take()?;
    drop(con);
    tokio::pin!(response);
    let result = loop {
        tokio::select! {
            biased;
            message = input.recv() => match message {
                Some(Input::Close) | None => break None,
                Some(Input::Data(bytes)) if bytes.contains(&3) => break None,
                Some(Input::Resize(c, r)) => console.lock().await.size = (c, r),
                _ => {}
            },
            result = &mut response => break Some(result),
        }
    };
    let mut con = console.lock().await;
    con.input = Some(input);
    con.closed |= result.is_none();
    result
}

fn asks_only_for_the_password(prompts: &[client::Prompt], dest: &Destination) -> bool {
    matches!(prompts, [prompt] if !prompt.echo && aster_proto::prompt::asks_for_the_password_of(&prompt.prompt, &dest.user, &dest.host))
}

async fn interactive_auth(handle: &mut Handle<Client>, dest: &Destination, req: &Request, console: &Shared, methods: &mut Option<MethodSet>, mut use_saved: bool) -> Result<bool, SessionError> {
    let user = dest.user.clone();
    let mut saved_sent = false;
    let mut reply = handle.authenticate_keyboard_interactive_start(user.clone(), None).await?;
    let mut rounds = 0;
    let mut remembered: Option<String> = None;
    loop {
        match reply {
            KeyboardInteractiveAuthResponse::Success => {
                if let Some(password) = remembered {
                    let key = crate::secrets::password_key(&user, &dest.host, dest.port);
                    if !with_secrets(req, move |store| store.set(&key, &password)).await.unwrap_or(false) { console.lock().await.warn("Could not save the password."); }
                }
                return Ok(true);
            }
            KeyboardInteractiveAuthResponse::Failure { remaining_methods, partial_success } => {
                if partial_success {
                    console.lock().await.note("Further authentication is required.");
                } else if saved_sent {
                    forget_password(dest, req, console).await;
                    if remaining_methods.contains(&MethodKind::KeyboardInteractive) {
                        saved_sent = false;
                        rounds = 0;
                        reply = handle.authenticate_keyboard_interactive_start(user.clone(), None).await?;
                        continue;
                    }
                } else {
                    console.lock().await.warn("Keyboard-interactive authentication was not accepted.");
                }
                *methods = Some(remaining_methods);
                break;
            }
            KeyboardInteractiveAuthResponse::InfoRequest { name, instructions, prompts } => {
                rounds += 1;
                if rounds > 10 {
                    console.lock().await.warn("Too many keyboard-interactive authentication rounds.");
                    break;
                }
                saved_sent = false;
                if std::mem::take(&mut use_saved) && asks_only_for_the_password(&prompts, dest) {
                    if let Some(password) = saved_password(dest, req).await {
                        saved_sent = true;
                        reply = handle.authenticate_keyboard_interactive_respond(vec![password]).await?;
                        continue;
                    }
                }
                use std::sync::atomic::{AtomicU64, Ordering};
                static REQUEST: AtomicU64 = AtomicU64::new(1);
                let id = REQUEST.fetch_add(1, Ordering::Relaxed);
                let remember = if req.remember && req.secrets.is_some() {
                    prompts.iter().position(|p| !p.echo && p.prompt.to_ascii_lowercase().contains("password"))
                } else { None };
                let prompts = prompts.into_iter().map(|p| InteractivePrompt { label: p.prompt, echo: p.echo }).collect();
                let challenge = InteractiveChallenge { id, name, instructions, prompts, remember };
                let answer = console.lock().await.ask_interactive(challenge).await.ok_or_else(String::new)?;
                let answers = answer.answers.ok_or_else(String::new)?;
                if answer.remember {
                    remembered = remember.and_then(|index| answers.get(index)).filter(|password| !password.is_empty()).cloned();
                }
                reply = panel_response(console, handle.authenticate_keyboard_interactive_respond(answers)).await.ok_or_else(String::new)??;
            }
        }
    }
    console.lock().await.finish_interactive();
    Ok(false)
}

async fn saved_password(dest: &Destination, req: &Request) -> Option<String> {
    let key = crate::secrets::password_key(&dest.user, &dest.host, dest.port);
    with_secrets(req, move |store| store.get(&key)).await.flatten()
}

async fn forget_password(dest: &Destination, req: &Request, console: &Shared) {
    let key = crate::secrets::password_key(&dest.user, &dest.host, dest.port);
    with_secrets(req, move |store| store.delete(&key)).await;
    console.lock().await.warn("The saved password was not accepted.");
}

async fn authenticate(handle: &mut Handle<Client>, dest: &Destination, req: &Request, console: &Shared) -> Result<(), SessionError> {
    let user = dest.user.clone();
    let rsa = match handle.best_supported_rsa_hash().await {
        Ok(Some(h)) => h,
        _ => Some(HashAlg::Sha256),
    };
    let mut methods: Option<MethodSet> = None;
    let mut identities = Identities { paths: dest.identities(&req.home), vault: HashMap::new(), known: None, offer: AgentKeys::Listed };

    if (dest.auth == SshAuth::Agent || (dest.auth == SshAuth::Auto && req.use_agent)) && allows(&methods, MethodKind::PublicKey) {
        if let Some(r) = agent_auth(handle, dest, rsa, &mut identities, req, console).await {
            if note(&r, &mut methods) {
                return Ok(());
            }
        }
    }

    if matches!(dest.auth, SshAuth::Auto | SshAuth::Key) && allows(&methods, MethodKind::PublicKey) {
        for path in &identities.paths {
            if !allows(&methods, MethodKind::PublicKey) { break; }
            if vault_identity(path).is_none() && !identity_file(path).await {
                if dest.explicit_identities {
                    console.lock().await.warn(&format!("Identity file {} not accessible.", path.display()));
                }
                continue;
            }
            console.lock().await.note(&format!("Trying key {}.", path.display()));
            let Some(key) = load_key(path, &mut identities.vault, console, req).await else { continue };
            let attempt = handle.authenticate_publickey(user.clone(), PrivateKeyWithHashAlg::new(Arc::new(key), rsa)).await?;
            if note(&attempt, &mut methods) {
                return Ok(());
            }
            if matches!(attempt, AuthResult::Failure { partial_success: true, .. }) {
                console.lock().await.note("Key accepted. Further authentication is required.");
            } else {
                console.lock().await.warn(&format!("The server rejected key {}.", path.display()));
            }
        }
    }

    if identities.known.as_ref().is_some_and(|known| dest.identities_only && !known.unreadable.is_empty()) && allows(&methods, MethodKind::PublicKey) {
        identities.offer = AgentKeys::Others;
        if let Some(r) = agent_auth(handle, dest, rsa, &mut identities, req, console).await {
            if note(&r, &mut methods) {
                return Ok(());
            }
        }
    }

    if matches!(dest.auth, SshAuth::Auto | SshAuth::Interactive) && allows(&methods, MethodKind::KeyboardInteractive)
        && interactive_auth(handle, dest, req, console, &mut methods, true).await? { return Ok(()); }

    if matches!(dest.auth, SshAuth::Auto | SshAuth::Password) && allows(&methods, MethodKind::Password) {
        let key = crate::secrets::password_key(&user, &dest.host, dest.port);
        let mut accepted = false;
        if let Some(stored) = saved_password(dest, req).await {
            let r = handle.authenticate_password(user.clone(), stored).await?;
            if note(&r, &mut methods) {
                return Ok(());
            }
            if matches!(r, AuthResult::Failure { partial_success: true, .. }) {
                accepted = true;
            } else {
                forget_password(dest, req, console).await;
            }
        }
        for attempt in 0..3 {
            if accepted || !allows(&methods, MethodKind::Password) { break; }
            let mut c = console.lock().await;
            if attempt > 0 {
                c.warn(&(c.diagnostic)(&Diagnostic::Retry));
            }
            let password = c.ask(&format!("{user}@{}'s password: ", dest.host), false).await.ok_or_else(String::new)?;
            drop(c);
            let r = handle.authenticate_password(user.clone(), password.clone()).await?;
            if note(&r, &mut methods) {
                offer_to_save(req, console, &format!("the password for {user}@{}", dest.host), move |s| s.set(&key, &password)).await;
                return Ok(());
            }
            accepted = matches!(r, AuthResult::Failure { partial_success: true, .. });
        }
        if accepted {
            console.lock().await.note("Password accepted. Further authentication is required.");
            if dest.auth == SshAuth::Auto && allows(&methods, MethodKind::KeyboardInteractive)
                && interactive_auth(handle, dest, req, console, &mut methods, false).await? { return Ok(()); }
        }
    }
    if handle.is_closed() { return Err(russh::Error::Disconnect.into()); }
    Err((console.lock().await.diagnostic)(&Diagnostic::Denied(format!("{user}@{}",dest.host))).into())
}

fn vault_identity(path: &std::path::Path) -> Option<&str> {
    path.to_str()?.strip_prefix(VAULT_IDENTITY_PREFIX)
}

async fn identity_file(path: &std::path::Path) -> bool {
    let path = path.to_owned();
    crate::file_work::run(move || path.is_file()).await.unwrap_or(false)
}

type VaultKeys = HashMap<String, Option<String>>;

struct Identities {
    paths: Vec<PathBuf>,
    vault: VaultKeys,
    known: Option<KnownKeys>,
    offer: AgentKeys,
}

struct KnownKeys {
    listed: Vec<PublicKey>,
    unreadable: Vec<String>,
    missing: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum AgentKeys { Listed, Others }

impl Identities {
    async fn known(&mut self, dest: &Destination, req: &Request) -> &KnownKeys {
        if self.known.is_none() {
            let paths = self.paths.clone();
            let found = crate::file_work::run(move || paths.iter().map(|path| {
                if vault_identity(path).is_some() { (None, true) } else { (public_identity(path), !matches!(path.try_exists(), Ok(false))) }
            }).collect()).await.unwrap_or_else(|_| vec![(None, true); self.paths.len()]);
            let mut known = KnownKeys { listed: Vec::new(), unreadable: Vec::new(), missing: Vec::new() };
            for (path, (mut key, present)) in self.paths.iter().zip(found) {
                if let Some(id) = vault_identity(path).filter(|_| dest.identities_only) {
                    key = vault_key(id, &mut self.vault, req).await.and_then(|encoded| crate::secrets::public_half(&encoded));
                }
                match key {
                    Some(key) => known.listed.push(key),
                    None if present => known.unreadable.push(path.display().to_string()),
                    None => known.missing.push(path.display().to_string()),
                }
            }
            self.known = Some(known);
        }
        self.known.as_ref().unwrap()
    }
}

async fn vault_key(id: &str, vault: &mut VaultKeys, req: &Request) -> Option<String> {
    if let Some(key) = vault.get(id) { return key.clone(); }
    let wanted = id.to_owned();
    let key = with_secrets(req, move |store| store.private_key(&wanted)).await.flatten();
    vault.insert(id.to_owned(), key.clone());
    key
}

async fn load_key(path: &std::path::Path, vault: &mut VaultKeys, console: &Shared, req: &Request) -> Option<russh::keys::PrivateKey> {
    let encoded = if let Some(id) = vault_identity(path) {
        match vault_key(id, vault, req).await {
            Some(key) => key,
            None => {
                console.lock().await.warn("The vault key is unavailable. Unlock the vault and check the key reference.");
                return None;
            }
        }
    } else {
        let source = path.to_owned();
        match crate::file_work::run(move || std::fs::read_to_string(source)).await.and_then(|result| result.map_err(|e| e.to_string())) {
            Ok(key) => key,
            Err(e) => {
                console.lock().await.warn(&format!("Cannot read {}: {e}", path.display()));
                return None;
            }
        }
    };
    let encoded = Arc::new(encoded);
    let source = encoded.clone();
    let decoded = match crate::file_work::run(move || russh::keys::decode_secret_key(&source, None)).await {
        Ok(decoded) => decoded,
        Err(e) => { console.lock().await.warn(&e); return None; }
    };
    match decoded {
        Ok(k) => return Some(k),
        Err(russh::keys::Error::KeyIsEncrypted) => {}
        Err(_) if encoded.trim_start().starts_with("-----BEGIN ENCRYPTED PRIVATE KEY-----") => {}
        Err(e) => {
            console.lock().await.warn(&format!("Cannot read {}: {e}", path.display()));
            return None;
        }
    }
    let saved = encoded.clone();
    let source = path.to_owned();
    if let Some(key) = with_secrets(req, move |store| crate::secrets::EncryptedIdentity::new(&saved).unlock_saved(&source, store)).await.flatten() {
        return Some(key);
    }
    for _ in 0..3 {
        let mut c = console.lock().await;
        let pass = c.ask(&format!("Enter passphrase for key '{}': ", path.display()), false).await?;
        if pass.is_empty() {
            return None;
        }
        drop(c);
        let source = encoded.clone();
        let (decoded, pass) = match crate::file_work::run(move || (russh::keys::decode_secret_key(&source, Some(&pass)), pass)).await {
            Ok(result) => result,
            Err(e) => { console.lock().await.warn(&e); return None; }
        };
        match decoded {
            Ok(k) => {
                let public = k.public_key().clone();
                offer_to_save(req, console, &format!("the passphrase for {}", path.display()), move |store| {
                    crate::secrets::EncryptedIdentity::new(&encoded).save(store, &public, &pass)
                }).await;
                return Some(k);
            }
            Err(_) => console.lock().await.warn("Bad passphrase, try again."),
        }
    }
    None
}

async fn offer_to_save(req: &Request, console: &Shared, what: &str, save: impl FnOnce(&dyn crate::secrets::Secrets) -> bool + Send + 'static) {
    if !req.remember || req.secrets.is_none() { return; }
    let mut c = console.lock().await;
    let prompt = format!("Save {what} for future connections (yes/no)? ");
    loop {
        match c.ask(&prompt, true).await.map(|a| a.trim().to_ascii_lowercase()) {
            Some(a) if a == "yes" || a == "y" => {
                drop(c);
                if !with_secrets(req, save).await.unwrap_or(false) {
                    console.lock().await.warn("Could not save it.");
                }
                return;
            }
            Some(a) if a == "no" || a == "n" || a.is_empty() => return,
            Some(_) => continue,
            None => return,
        }
    }
}

fn forwards_agent(dest: &Destination, req: &Request) -> bool {
    dest.forward_agent.unwrap_or(req.forward_agent) && dest.agent.as_deref() != Some("none")
}

#[cfg(windows)]
const AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

#[derive(Clone, PartialEq, Eq, Hash)]
struct AgentSource {
    path: Option<String>,
    mode: WindowsAgent,
    pipe: String,
}

impl AgentSource {
    fn new(dest: &Destination, req: &Request) -> Self {
        Self { path: dest.agent.clone(), mode: req.windows_agent, pipe: req.agent_pipe.clone() }
    }

    #[cfg(windows)]
    fn pipe_name(&self) -> Option<&str> {
        self.path.as_deref().or_else(|| (self.mode != WindowsAgent::Pageant).then_some(if self.pipe.is_empty() { AGENT_PIPE } else { &self.pipe }))
    }

    #[cfg(windows)]
    fn pageant(&self) -> bool {
        self.path.is_none() && self.mode != WindowsAgent::NamedPipe
    }
}

trait AgentStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AgentStream for T {}

async fn local_agent(source: &AgentSource, _slot: crate::incoming::Slot) -> std::io::Result<Box<dyn AgentStream>> {
    #[cfg(windows)]
    {
        if let Some(path) = source.pipe_name() {
            let path = path.to_owned();
            match crate::incoming::blocking_open(_slot, move || tokio::net::windows::named_pipe::ClientOptions::new().open(path)).await {
                Ok(pipe) => return Ok(Box::new(pipe)),
                Err(e) if !source.pageant() => return Err(e),
                Err(_) => {}
            }
        }
        let agent = AgentClient::connect_pageant().await.map_err(std::io::Error::other)?;
        Ok(Box::new(agent.into_inner()))
    }
    #[cfg(not(windows))]
    {
        let socket = match &source.path {
            Some(p) => p.clone(),
            None => std::env::var("SSH_AUTH_SOCK").map_err(|_| std::io::Error::from(std::io::ErrorKind::NotFound))?,
        };
        Ok(Box::new(tokio::net::UnixStream::connect(socket).await?))
    }
}

async fn agent_auth(handle: &mut Handle<Client>, dest: &Destination, rsa: Option<HashAlg>, identities: &mut Identities, req: &Request, console: &Shared) -> Option<AuthResult> {
    let source = AgentSource::new(dest, req);
    if source.path.as_deref() == Some("none") {
        return None;
    }
    #[cfg(windows)]
    {
        if let Some(path) = source.pipe_name() {
            if let Ok(agent) = AgentClient::connect_named_pipe(path).await {
                if let Some(r) = try_agent(handle, dest, rsa, agent, identities, req, console).await {
                    return Some(r);
                }
            }
        }
        if source.pageant() {
            if let Ok(agent) = AgentClient::connect_pageant().await {
                return try_agent(handle, dest, rsa, agent, identities, req, console).await;
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        let agent = match source.path.as_deref() {
            Some(p) => AgentClient::connect_uds(p).await.ok()?,
            None => AgentClient::connect_env().await.ok()?,
        };
        try_agent(handle, dest, rsa, agent, identities, req, console).await
    }
}

fn public_identity(path: &std::path::Path) -> Option<PublicKey> {
    let mut beside = path.as_os_str().to_owned();
    beside.push(".pub");
    russh::keys::load_public_key(path).ok()
        .or_else(|| crate::secrets::public_half(&std::fs::read_to_string(path).ok()?))
        .or_else(|| russh::keys::load_public_key(beside).ok())
}

fn agent_order(agent: Vec<PublicKey>, files: &[PublicKey], only: bool) -> Vec<PublicKey> {
    let (mut keys, others): (Vec<_>, Vec<_>) = agent.into_iter().partition(|key| files.iter().any(|file| file.key_data() == key.key_data()));
    if !only { keys.extend(others); }
    keys
}

async fn try_agent<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(handle: &mut Handle<Client>, dest: &Destination, rsa: Option<HashAlg>, mut agent: AgentClient<S>, identities: &mut Identities, req: &Request, console: &Shared) -> Option<AuthResult> {
    let held = match agent.request_identities().await {
        Ok(ids) => ids,
        Err(error) => {
            console.lock().await.warn(&format!("Cannot list agent identities: {error}"));
            return None;
        }
    };
    let offer = identities.offer;
    if offer == AgentKeys::Listed { console.lock().await.note(&format!("Agent identities: {}.", held.len())); }
    let mut keys: Vec<_> = held.into_iter().filter_map(|id| match id { AgentIdentity::PublicKey { key, .. } => Some(key), _ => None }).collect();
    if keys.is_empty() { return None; }
    let known = identities.known(dest, req).await;
    let offered = keys.len();
    match offer {
        AgentKeys::Listed => keys = agent_order(keys, &known.listed, dest.identities_only),
        AgentKeys::Others => keys.retain(|key| !known.listed.iter().any(|file| file.key_data() == key.key_data())),
    }
    if offer == AgentKeys::Listed && keys.len() < offered {
        let mut text = if known.unreadable.is_empty() {
            format!("Skipped {} agent keys: IdentitiesOnly allows only the listed identity files.", offered - keys.len())
        } else {
            format!("IdentitiesOnly cannot be applied without the public key of {}: offering every agent key, the listed keys and files first.", known.unreadable.join(", "))
        };
        if !known.missing.is_empty() { text.push_str(&format!(" Not found: {}.", known.missing.join(", "))); }
        console.lock().await.note(&text);
    }
    let mut last = None;
    for key in keys {
        let fingerprint = key.fingerprint(HashAlg::Sha256);
        console.lock().await.note(&format!("Trying agent key {fingerprint}."));
        let hash = if key.algorithm().is_rsa() { rsa } else { None };
        match handle.authenticate_publickey_with(&dest.user, key, hash, &mut agent).await {
            Ok(AuthResult::Success) => return Some(AuthResult::Success),
            Ok(AuthResult::Failure { remaining_methods, partial_success }) => {
                if partial_success {
                    console.lock().await.note("Agent key accepted. Further authentication is required.");
                } else {
                    console.lock().await.warn(&format!("The server rejected agent key {fingerprint}."));
                }
                let another = remaining_methods.contains(&MethodKind::PublicKey);
                last = Some(AuthResult::Failure { remaining_methods, partial_success });
                if !another { break; }
            }
            Err(error) => console.lock().await.warn(&format!("Cannot use agent key {fingerprint}: {error}")),
        }
    }
    last
}

#[cfg(test)]
#[path = "../test/client.rs"]
mod tests;
