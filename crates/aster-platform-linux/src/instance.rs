use std::io::{self, Write};
use aster_platform::instance::{self as wire, Query};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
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

pub fn listen_queries(wake: Arc<dyn Fn() + Send + Sync>, queries: Sender<Query>) -> Option<Receiver<String>> { listen_inner(wake, Some(queries)) }

fn listen_inner(wake: Arc<dyn Fn() + Send + Sync>, queries: Option<Sender<Query>>) -> Option<Receiver<String>> {
    let path = path();
    if UnixStream::connect(&path).is_ok() {
        return None;
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).ok()?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).ok()?;
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new().name("aster-instance".into()).spawn(move || {
        let workers = wire::Workers::default();
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            if same_user(&stream).is_err() { continue; }
            let Some(slot) = workers.acquire() else { continue };
            let timeout = Some(std::time::Duration::from_secs(30));
            if stream.set_read_timeout(timeout).and_then(|_| stream.set_write_timeout(timeout)).is_err() { continue; }
            let (tx, queries, wake) = (tx.clone(), queries.clone(), wake.clone());
            let _ = std::thread::Builder::new().name("aster-instance-client".into()).spawn(move || {
                let _slot = slot;
                let _ = wire::receive(stream, &tx, queries.as_ref(), &*wake);
            });
        }
    });
    spawned.ok().map(|_| rx)
}

pub fn query(message: &str) -> io::Result<String> {
    let mut stream = UnixStream::connect(path())?;
    same_user(&stream)?;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(std::time::Duration::from_secs(30)))?;
    wire::write_request(&mut stream, message)?;
    stream.shutdown(std::net::Shutdown::Write)?;
    wire::read_reply(&mut stream)
}

pub fn send(message: &str) -> bool {
    match UnixStream::connect(path()) {
        Ok(mut stream) => stream.set_write_timeout(Some(std::time::Duration::from_secs(30))).and_then(|_| stream.write_all(message.as_bytes())).and_then(|()| stream.flush()).is_ok(),
        Err(_) => false,
    }
}

#[cfg(test)]
#[path = "../test/instance.rs"]
mod tests;
