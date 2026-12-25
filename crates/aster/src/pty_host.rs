use aster_core::profile::Stream;
use aster_core::session::{NodeState, WindowState};
use aster_platform::host::persistent::{Client, Host, Refused, SessionInfo};
use aster_platform::{Platform, PlatformError, SpawnRequest, Spawned};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(100);
const START_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Idle(Option<Instant>);

impl Idle {
    fn accept_timeout(&self, now: Instant, handover: bool) -> Duration {
        let max = if handover { POLL } else { Duration::from_secs(1) };
        let Some(since) = self.0 else { return max };
        let left = (since + IDLE_TIMEOUT).saturating_duration_since(now).min(max);
        Duration::from_millis(left.as_nanos().div_ceil(1_000_000) as u64)
    }

    fn expired(&mut self, now: Instant, empty: bool) -> bool {
        if !empty {
            self.0 = None;
            return false;
        }
        now.duration_since(*self.0.get_or_insert(now)) >= IDLE_TIMEOUT
    }
}

struct ClientCount(Arc<AtomicUsize>);

impl ClientCount {
    fn enter(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::Relaxed);
        Self(count.clone())
    }
}

impl Drop for ClientCount {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::Release); }
}

fn token_path<P: Platform>() -> io::Result<PathBuf> {
    crate::config_dir::<P>().map(|dir| dir.join("pty-host.token")).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "configuration directory unavailable"))
}

fn publish_token<P: Platform>(token: &str) -> io::Result<()> {
    let path = token_path::<P>()?;
    std::fs::create_dir_all(path.parent().unwrap())?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let temp = path.with_extension(format!("{}.{nonce}.tmp", std::process::id()));
    let mut file = P::create_pty_host_token(&temp)?;
    let result = (|| {
        file.write_all(token.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, &path)
    })();
    if result.is_err() { let _ = std::fs::remove_file(temp); }
    result
}

#[derive(Debug)]
struct ForeignHost;

impl std::fmt::Display for ForeignHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(aster_core::session::foreign_host_warning())
    }
}

impl std::error::Error for ForeignHost {}

fn is_foreign(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|error| error.is::<ForeignHost>())
}

pub fn foreign_notice(error: &io::Error, shown: &AtomicBool) -> Option<String> {
    (is_foreign(error) && !shown.swap(true, Ordering::Relaxed)).then(|| error.to_string())
}

fn read_token(path: &std::path::Path) -> Option<String> {
    let mut token = String::with_capacity(64);
    std::fs::File::open(path).ok()?.take(65).read_to_string(&mut token).ok()?;
    (token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(token)
}

fn establish<T>(start: Option<impl FnOnce() -> io::Result<()>>, foreign: &AtomicBool, mut attempt: impl FnMut() -> io::Result<T>, pause: impl Fn(Duration)) -> io::Result<T> {
    let mut result = attempt();
    if !foreign.load(Ordering::Relaxed) {
        for _ in 0..15 {
            if !result.as_ref().is_err_and(is_foreign) { break; }
            pause(Duration::from_millis(20));
            result = attempt();
        }
    }
    foreign.store(result.as_ref().is_err_and(is_foreign), Ordering::Relaxed);
    let refused = |error: &io::Error| matches!(error.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::Unsupported);
    let Some(start) = start.filter(|_| result.as_ref().is_err_and(|error| !is_foreign(error) && !refused(error))) else { return result };
    start()?;
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match attempt() {
            Err(error) if !refused(&error) && Instant::now() < deadline => pause(Duration::from_millis(30)),
            result => return result,
        }
    }
}

fn connect<P: Platform>(start: bool) -> io::Result<Client> {
    let endpoint = P::pty_host_endpoint()?;
    let path = token_path::<P>()?;
    let attempt = || {
        let connection = P::connect_pty_host(&endpoint)?;
        let foreign = || io::Error::other(ForeignHost);
        let token = read_token(&path).ok_or_else(foreign)?;
        Client::connect(connection, &token).map_err(|error| if error.get_ref().is_some_and(|e| e.is::<Refused>()) { foreign() } else { error })
    };
    static FOREIGN: AtomicBool = AtomicBool::new(false);
    establish(start.then_some(|| P::start_pty_host(&endpoint)), &FOREIGN, attempt, std::thread::sleep)
}

pub fn kill_detached<P: Platform>(id: u64) {
    if let Err(error) = connect::<P>(false).and_then(|mut client| client.kill_detached(id)) {
        if !matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) {
            tracing::warn!("could not close detached terminal session: {error}");
        }
    }
}

#[cfg(any(windows, test))]
fn owns_no_sessions(error: &io::Error) -> bool {
    is_foreign(error) || matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused)
}

#[cfg(windows)]
pub fn close_for_uninstall<P: Platform>() -> io::Result<()> {
    let mut client = match connect::<P>(false) {
        Ok(client) => client,
        Err(error) if owns_no_sessions(&error) => return Ok(()),
        Err(error) => return Err(error),
    };
    for session in client.list()? {
        client.kill(session.id)?;
    }
    Ok(())
}

fn match_sessions(saved: &[Option<u64>], live: Vec<SessionInfo>) -> Vec<Option<SessionInfo>> {
    let mut live: HashMap<_, _> = live.into_iter().map(|info| (info.id, info)).collect();
    let mut panes = Vec::with_capacity(saved.len());
    for id in saved { panes.push(id.and_then(|id| live.remove(&id))); }
    panes
}

fn saved_ids(node: &NodeState, ids: &mut Vec<Option<u64>>) {
    match node {
        NodeState::Viewer { .. } => ids.push(None),
        NodeState::Pane(pane) => ids.push(pane.host_id.filter(|_| pane.profile.is_local() && !pane.profile.elevated)),
        NodeState::Split { a, b, .. } => {
            saved_ids(a, ids);
            saved_ids(b, ids);
        }
    }
}

pub fn restore_ids(windows: &[WindowState]) -> Vec<Option<u64>> {
    let mut ids = Vec::new();
    for tab in windows.iter().flat_map(WindowState::all_tabs) { saved_ids(&tab.root, &mut ids); }
    ids
}

pub fn restore<P: Platform>(ids: &[Option<u64>]) -> io::Result<HashMap<u64, SessionInfo>> {
    let mut client = connect::<P>(false)?;
    let panes = match_sessions(ids, client.list()?);
    Ok(panes.into_iter().flatten().map(|info| (info.id, info)).collect())
}

pub fn manage<P: Platform>(kill: Option<u64>) -> io::Result<Vec<SessionInfo>> {
    match connect::<P>(false) {
        Ok(mut client) => {
            if let Some(id) = kill { client.kill_detached(id)?; }
            client.detached()
        },
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

pub fn resume<P: Platform>(id: u64) -> io::Result<Hosted> {
    let mut client = connect::<P>(false)?;
    let info = client.detached()?.into_iter().find(|s| s.id == id).ok_or_else(|| io::Error::other("terminal session is no longer detached"))?;
    let (spawned, replay) = client.attach_detached(id)?;
    Ok(Hosted { spawned, replay, previous_size: Some((info.cols, info.rows)) })
}

pub struct Hosted {
    pub spawned: Spawned,
    pub replay: Vec<u8>,
    pub previous_size: Option<(u16, u16)>,
}

pub enum SpawnError {
    Unavailable(io::Error),
    Failed(io::Error),
}

pub fn spawn<P: Platform>(request: &SpawnRequest, title: &str, profile: Option<&str>, stream: Option<&Stream>, previous: Option<SessionInfo>) -> Result<Hosted, SpawnError> {
    if let Some(info) = previous {
        match connect::<P>(false).and_then(|client| client.attach(info.id)) {
            Ok((spawned, replay)) => return Ok(Hosted { spawned, replay, previous_size: Some((info.cols, info.rows)) }),
            Err(error) => tracing::warn!("could not reattach local shell: {error}"),
        }
    }
    let mut client = connect::<P>(true).map_err(SpawnError::Unavailable)?;
    let options = stream.map(serde_json::to_string).transpose().map_err(|error| SpawnError::Failed(error.into()))?.unwrap_or_default();
    let id = client.spawn_profile(request, title, &options, profile).map_err(SpawnError::Failed)?;
    attach_new(client, id, || connect::<P>(false))
}

fn attach_new(client: Client, id: u64, reconnect: impl FnOnce() -> io::Result<Client>) -> Result<Hosted, SpawnError> {
    match client.attach_fresh(id) {
        Ok(spawned) => Ok(Hosted { spawned, replay: Vec::new(), previous_size: None }),
        Err(error) => {
            if let Err(kill_error) = reconnect().and_then(|mut client| client.kill_detached(id)) {
                tracing::warn!("could not close an unclaimed terminal session: {kill_error}");
            }
            Err(SpawnError::Failed(error))
        }
    }
}

pub fn run<P: Platform>(endpoint: &str, extra: &[String]) -> i32 {
    let path = crate::config_dir::<P>().map(|dir| dir.join("aster-pty-host.log"));
    let log = crate::log::open(path.as_deref());
    tracing_subscriber::fmt().with_ansi(false).with_writer(move || log.clone()).with_max_level(tracing::Level::INFO).init();
    match serve::<P>(endpoint, extra) {
        Ok(()) => 0,
        Err(error) => {
            tracing::error!("persistent terminal host: {error}");
            1
        }
    }
}

struct Server {
    listener: Box<dyn aster_platform::host::persistent::Listener>,
    token: Arc<str>,
    host: Arc<Host>,
}

#[cfg(any(test,target_os = "linux"))]
fn adopt_transferred<T>(sessions: impl IntoIterator<Item=(SessionInfo,Vec<u8>,T)>, mut adopt: impl FnMut(SessionInfo,Vec<u8>,T) -> Result<(),PlatformError>) {
    for (info,replay,spawned) in sessions {
        let id = info.id;
        if let Err(error) = adopt(info,replay,spawned) { tracing::warn!(session = id, reason = %error.message, "could not install transferred shell"); }
    }
}

#[cfg(any(test, target_os = "linux"))]
fn handover_fd(extra: &[String]) -> io::Result<Option<i32>> {
    if extra.first().is_none_or(|flag| flag != "--handover") { return Ok(None); }
    extra.get(1).and_then(|v| v.parse().ok()).map(Some).ok_or_else(|| io::ErrorKind::InvalidInput.into())
}

fn server<P: Platform>(endpoint: &str, _extra: &[String]) -> io::Result<Option<Server>> {
    #[cfg(target_os = "linux")]
    if let Some(fd) = handover_fd(_extra)? {
        let transfer = unsafe { aster_platform_linux::handover::restore_inherited(endpoint,fd) }?;
        let host = Arc::new(Host::new(transfer.next));
        adopt_transferred(transfer.sessions, |info,replay,spawned| host.adopt(info,replay,spawned));
        return Ok(Some(Server { listener:transfer.listener, token:Arc::from(transfer.token),host }));
    }
    let listener = match P::listen_pty_host(endpoint) {
        Ok(listener) => listener,
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut random = [0; 40];
    getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
    let mut token = String::with_capacity(64);
    for byte in &random[..32] { write!(&mut token, "{byte:02x}").unwrap(); }
    publish_token::<P>(&token)?;
    let token: Arc<str> = Arc::from(token);
    let host = Arc::new(Host::new(u64::from_le_bytes(random[32..].try_into().unwrap())));
    Ok(Some(Server {listener,token,host}))
}

fn start_client(clients: &Arc<AtomicUsize>, serve: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let client = ClientCount::enter(clients);
    crate::worker::spawn("aster-pty-host-client", move || {
        let _client = client;
        serve();
    })
}

fn serve<P: Platform>(endpoint: &str, extra: &[String]) -> io::Result<()> {
    let Some(Server {mut listener,token,host}) = server::<P>(endpoint, extra)? else { return Ok(()) };
    #[cfg(target_os = "linux")]
    let mut upgrade = aster_platform_linux::handover::Upgrade::watch();
    let clients = Arc::new(AtomicUsize::new(0));
    let mut retry = aster_platform::accept::AcceptRetry::default();
    let mut idle = Idle::default();
    tracing::info!("persistent terminal host started");
    loop {
        let empty = clients.load(Ordering::Acquire) == 0 && host.is_empty();
        if idle.expired(Instant::now(), empty) {
            tracing::info!("persistent terminal host stopped after idle timeout");
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        if clients.load(Ordering::Acquire) == 0 {
            if let Some(upgrade) = &mut upgrade {
                if let Err(e) = upgrade.check(&host,&*listener,endpoint,&token) { tracing::warn!("terminal host replacement deferred: {e}"); }
            }
        }
        #[cfg(target_os = "linux")]
        let handover = upgrade.is_some() && clients.load(Ordering::Acquire) == 0;
        #[cfg(not(target_os = "linux"))]
        let handover = false;
        let accepted = retry.poll(|| listener.accept(idle.accept_timeout(Instant::now(), handover)),
            std::thread::sleep, |kind| tracing::warn!("terminal host accept deferred: {kind}"))?;
        if let Some(connection) = accepted {
            idle.0 = None;
            let host = host.clone();
            let token = token.clone();
            if let Err(error) = start_client(&clients, move || {
                let spawn = |request: &SpawnRequest, options: &str| {
                    let stream: Option<Stream> = if options.is_empty() { None } else {
                        Some(serde_json::from_str(options).map_err(|error| PlatformError::new(-1, format!("invalid terminal stream options: {error}")))?)
                    };
                    crate::stream::Prepared::spawn(stream.as_ref(), || P::spawn(request))
                };
                if let Err(error) = host.serve(connection, &token, &spawn) {
                    if !matches!(error.kind(), io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof | io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) {
                        tracing::warn!("persistent terminal host connection: {error}");
                    }
                }
            }) {
                tracing::warn!("terminal host client: {error}");
                std::thread::sleep(POLL);
            }
        }
    }
}

#[cfg(test)]
#[path = "../test/pty_host.rs"]
mod tests;
