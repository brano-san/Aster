use std::io;
use aster_platform::instance::{self as wire, QuerySink};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

fn same_user(stream: &UnixStream) -> io::Result<()> {
    let mut peer = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, peer.as_mut_ptr().cast(), &mut len) };
    if rc != 0 { return Err(io::Error::last_os_error()); }
    if len as usize != std::mem::size_of::<libc::ucred>() || unsafe { peer.assume_init().uid != libc::geteuid() } {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    Ok(())
}

fn path() -> PathBuf {
    if let Some(own) = std::env::var_os("ASTER_INSTANCE") {
        return std::env::temp_dir().join(own);
    }
    match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_dir()) {
        Some(dir) => dir.join("aster-instance.sock"),
        None => std::env::temp_dir().join(format!("aster-instance-{}.sock", unsafe { libc::getuid() })),
    }
}

pub fn listen(wake: Arc<dyn Fn() + Send + Sync>) -> Option<Receiver<String>> { listen_inner(wake, None) }

pub fn listen_queries(wake: Arc<dyn Fn() + Send + Sync>, queries: QuerySink) -> Option<Receiver<String>> { listen_inner(wake, Some(queries)) }

fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    name.into()
}

fn bind_listener(path: &Path) -> io::Result<UnixListener> {
    let uid = unsafe { libc::geteuid() };
    let lock = std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(lock_path(path))?;
    let info = lock.metadata()?;
    if !info.is_file() || info.uid() != uid { return Err(io::ErrorKind::PermissionDenied.into()); }
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 { return Err(io::Error::last_os_error()); }
    match std::fs::symlink_metadata(path) {
        Ok(info) if info.file_type().is_socket() && info.uid() == uid => {
            match UnixStream::connect(path) {
                Ok(_) => return Err(io::ErrorKind::AddrInUse.into()),
                Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => std::fs::remove_file(path)?,
                Err(error) => return Err(error),
            }
        }
        Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn listen_inner(wake: Arc<dyn Fn() + Send + Sync>, queries: Option<QuerySink>) -> Option<Receiver<String>> {
    listen_on(bind_listener(&path()).ok()?, wake, queries, || true).ok().map(|(rx, _)| rx)
}

fn listen_on(listener: UnixListener, wake: Arc<dyn Fn() + Send + Sync>, queries: Option<QuerySink>, running: impl Fn() -> bool + Send + 'static) -> io::Result<(Receiver<String>, std::thread::JoinHandle<()>)> {
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new().name("aster-instance".into()).spawn(move || {
        let server = wire::Server::default();
        let mut retry = aster_platform::accept::AcceptRetry::default();
        for stream in listener.incoming() {
            if !running() { break; }
            let stream = match stream {
                Ok(stream) => { retry.reset(); stream }
                Err(error) => {
                    let kind = error.kind();
                    if matches!(error.raw_os_error(), Some(libc::EBADF | libc::ENOTSOCK)) {
                        tracing::error!("instance listener stopped: {error}");
                        break;
                    }
                    match retry.wait(error, std::thread::sleep) {
                        Ok(true) => tracing::warn!("instance accept deferred: {kind}"),
                        Ok(false) => {}
                        Err(e) => { tracing::error!("instance listener stopped: {e}"); break; }
                    }
                    continue;
                }
            };
            if same_user(&stream).is_err() { continue; }
            server.serve(stream, tx.clone(), queries.clone(), wake.clone(), |s, timeout| {
                s.set_read_timeout(Some(timeout))?;
                s.set_write_timeout(Some(timeout))
            });
        }
    });
    spawned.map(|worker| (rx, worker))
}

pub fn query(message: &str) -> io::Result<String> {
    query_at(&path(), message)
}

fn query_at(path: &Path, message: &str) -> io::Result<String> {
    let mut stream = UnixStream::connect(path)?;
    same_user(&stream)?;
    stream.set_write_timeout(Some(std::time::Duration::from_secs(30)))?;
    wire::write_request(&mut stream, message)?;
    stream.shutdown(std::net::Shutdown::Write)?;
    query_reply(&mut stream, std::time::Instant::now, |s, left| s.set_read_timeout(Some(left)))
}

fn query_reply<S: io::Read>(stream: S, now: impl Fn() -> std::time::Instant, timeout: impl Fn(&mut S, std::time::Duration) -> io::Result<()>) -> io::Result<String> {
    wire::read_reply_with_clock(stream, now, timeout)
}

fn deliver(mut stream: UnixStream, message: &str, check: impl FnOnce(&UnixStream) -> io::Result<()>) -> io::Result<()> {
    check(&stream)?;
    let limit = Some(std::time::Duration::from_secs(2));
    stream.set_read_timeout(limit)?;
    stream.set_write_timeout(limit)?;
    wire::forward(&mut stream, message)
}

pub fn send(message: &str) -> bool {
    UnixStream::connect(path()).and_then(|stream| deliver(stream, message, same_user)).is_ok()
}

#[cfg(test)]
#[path = "../test/instance.rs"]
mod tests;
