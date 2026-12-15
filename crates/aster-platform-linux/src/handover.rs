use aster_platform::host::persistent::{Host,Listener,SessionInfo};
use aster_platform::host::PROTOCOL_VERSION;
use aster_platform::host_transfer::{Bundle,MAX_SESSIONS};
use aster_platform::Spawned;
use std::fs::{File,OpenOptions};
use std::io::{self,Read,Seek};
use std::os::fd::{AsRawFd,FromRawFd,RawFd};
use std::os::unix::fs::{MetadataExt,OpenOptionsExt};
use std::os::unix::net::UnixDatagram;
use std::os::unix::process::CommandExt;
use std::path::{Path,PathBuf};
use std::process::Stdio;
use std::time::{Duration,Instant};

const SEALS: libc::c_int = libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;

fn bad() -> io::Error { io::Error::new(io::ErrorKind::InvalidData,"invalid terminal host transfer") }

fn send_files(socket: &UnixDatagram,files: &[File]) -> io::Result<()> {
    let descriptor_bytes = files.len() * size_of::<RawFd>();
    let bytes = unsafe { libc::CMSG_SPACE(descriptor_bytes as _) as usize };
    let mut control = vec![0usize;bytes.div_ceil(size_of::<usize>())];
    let mut version = [PROTOCOL_VERSION];
    let mut io = libc::iovec { iov_base:version.as_mut_ptr().cast(),iov_len:1 };
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut io; msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr().cast(); msg.msg_controllen = bytes as _;
    unsafe {
        let c = libc::CMSG_FIRSTHDR(&msg);
        if c.is_null() { return Err(bad()); }
        (*c).cmsg_level = libc::SOL_SOCKET; (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(descriptor_bytes as _) as _;
        for (i,file) in files.iter().enumerate() { libc::CMSG_DATA(c).cast::<RawFd>().add(i).write_unaligned(file.as_raw_fd()); }
        if libc::sendmsg(socket.as_raw_fd(),&msg,libc::MSG_NOSIGNAL) != 1 { return Err(io::Error::last_os_error()); }
    }
    Ok(())
}

fn receive_files(socket: &UnixDatagram) -> io::Result<Vec<File>> {
    let capacity = unsafe { libc::CMSG_SPACE(((MAX_SESSIONS+3)*size_of::<RawFd>()) as _) as usize };
    let mut control = vec![0usize;capacity.div_ceil(size_of::<usize>())];
    let mut version = [0u8];
    let mut io = libc::iovec { iov_base:version.as_mut_ptr().cast(),iov_len:1 };
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut io; msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr().cast(); msg.msg_controllen = capacity as _;
    let mut files = Vec::new();
    unsafe {
        let n = libc::recvmsg(socket.as_raw_fd(),&mut msg,libc::MSG_CMSG_CLOEXEC | libc::MSG_DONTWAIT);
        if n < 0 { return Err(io::Error::last_os_error()); }
        let mut c = libc::CMSG_FIRSTHDR(&msg);
        while !c.is_null() {
            if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                let bytes = (*c).cmsg_len.checked_sub(libc::CMSG_LEN(0) as _).ok_or_else(bad)? as usize;
                for i in 0..bytes/size_of::<RawFd>() { files.push(File::from_raw_fd(libc::CMSG_DATA(c).cast::<RawFd>().add(i).read_unaligned())); }
            }
            c = libc::CMSG_NXTHDR(&msg,c);
        }
        if n != 1 || version != [PROTOCOL_VERSION] || msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 { return Err(bad()); }
    }
    Ok(files)
}

pub struct Restored {
    pub listener: Box<dyn Listener>,
    pub token: String,
    pub next: u64,
    pub sessions: Vec<(SessionInfo,Vec<u8>,Spawned)>,
}

fn adopted<T>(id: u64, result: io::Result<T>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!(session = id, %error, "could not adopt shell");
            None
        }
    }
}

pub fn restore_inherited(endpoint: &str, fd: RawFd) -> io::Result<Restored> {
    let transfer = restore(endpoint, fd)?;
    unsafe { libc::close(fd); }
    Ok(transfer)
}

pub fn restore(endpoint: &str, fd: RawFd) -> io::Result<Restored> {
    if fd < 3 || endpoint != crate::pty_host::endpoint()? { return Err(bad()); }
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if copy < 0 { return Err(io::Error::last_os_error()); }
    let socket = unsafe { UnixDatagram::from_raw_fd(copy) };
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = size_of::<libc::ucred>() as libc::socklen_t;
    if unsafe { libc::getsockopt(copy,libc::SOL_SOCKET,libc::SO_PEERCRED,(&mut cred as *mut libc::ucred).cast(),&mut length) } != 0 ||
        length as usize != size_of::<libc::ucred>() || cred.pid != std::process::id() as i32 || cred.uid != unsafe { libc::geteuid() } { return Err(bad()); }
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 || flags & libc::FD_CLOEXEC != 0 { return Err(bad()); }
    if unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 { return Err(io::Error::last_os_error()); }
    let mut files = receive_files(&socket)?.into_iter();
    let mut meta = files.next().ok_or_else(bad)?;
    let seals = unsafe { libc::fcntl(meta.as_raw_fd(),libc::F_GET_SEALS) };
    if seals < 0 || seals & SEALS != SEALS { return Err(bad()); }
    let bundle = Bundle::read(&mut meta)?;
    let socket = files.next().ok_or_else(bad)?;
    let lock = files.next().ok_or_else(bad)?;
    if files.len() != bundle.sessions.len() { return Err(bad()); }
    let listener = crate::pty_host::recover_listener(endpoint,socket,lock)?;
    let mut sessions = Vec::new();
    for (record,master) in bundle.sessions.into_iter().zip(files) {
        if let Some(spawned) = adopted(record.info.id,crate::pty::adopt(master,record.info.pid,&record.startup)) {
            sessions.push((record.info,record.replay,spawned));
        }
    }
    Ok(Restored { listener,token:bundle.token,next:bundle.next,sessions })
}

pub struct Upgrade { path: PathBuf, old: (u64,u64,u32), next_check: Instant }

impl Upgrade {
    pub fn watch() -> Option<Self> {
        let path = std::env::current_exe().ok()?;
        let current = File::open("/proc/self/exe").ok()?.metadata().ok()?;
        Some(Self {path,old:(current.dev(),current.ino(),current.uid()),next_check:Instant::now()})
    }

    fn replacement(&mut self, now: Instant) -> io::Result<Option<File>> {
        if now < self.next_check { return Ok(None); }
        self.next_check = now + Duration::from_secs(30);
        let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&self.path)?;
        let meta = file.metadata()?;
        if (meta.dev(),meta.ino()) == (self.old.0,self.old.1) {
            self.next_check = now + Duration::from_secs(2);
            return Ok(None);
        }
        if !meta.is_file() || meta.uid() != self.old.2 || meta.mode() & 0o022 != 0 || meta.mode() & 0o111 == 0 { return Err(io::ErrorKind::PermissionDenied.into()); }
        Ok(Some(file))
    }

    pub fn check(&mut self,host: &Host,listener: &dyn Listener,endpoint: &str,token: &str) -> io::Result<()> {
        let Some(file) = self.replacement(Instant::now())? else { return Ok(()) };
        let exe = PathBuf::from(format!("/proc/self/fd/{}",file.as_raw_fd()));
        check_version(&exe)?;
        host.with_handover(token,|bundle,masters| replace(&exe,listener,endpoint,bundle,masters))
    }
}

fn check_version(exe: &Path) -> io::Result<()> {
    let mut child = crate::child_env::command(exe).arg("--pty-host-protocol").stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped()).spawn()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() { return Err(io::ErrorKind::Unsupported.into()); }
            let mut stdout = child.stdout.take().ok_or_else(bad)?;
            let fd = stdout.as_raw_fd();
            let flags = unsafe { libc::fcntl(fd,libc::F_GETFL) };
            if flags < 0 || unsafe { libc::fcntl(fd,libc::F_SETFL,flags | libc::O_NONBLOCK) } < 0 { return Err(io::Error::last_os_error()); }
            let mut bytes = [0;16];
            let length = stdout.read(&mut bytes)?;
            if bytes[..length] != *format!("{PROTOCOL_VERSION}\n").as_bytes() { return Err(io::ErrorKind::Unsupported.into()); }
            return Ok(());
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn transfer_socket(listener: &dyn Listener, bundle: Bundle, masters: Vec<File>) -> io::Result<UnixDatagram> {
    let memfd = unsafe { libc::memfd_create(c"aster-host-transfer".as_ptr(),libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
    if memfd < 0 { return Err(io::Error::last_os_error()); }
    let mut metadata = unsafe { File::from_raw_fd(memfd) };
    bundle.write(&mut metadata)?;
    metadata.rewind()?;
    if unsafe { libc::fcntl(memfd,libc::F_ADD_SEALS,SEALS) } < 0 { return Err(io::Error::last_os_error()); }
    let mut fds = vec![metadata];
    fds.extend(listener.handover_files()?);
    fds.extend(masters);
    let (send,recv) = UnixDatagram::pair()?;
    send_files(&send,&fds)?;
    Ok(recv)
}

fn replace(exe: &Path,listener: &dyn Listener,endpoint: &str,bundle: Bundle,masters: Vec<File>) -> io::Result<()> {
    let recv = transfer_socket(listener, bundle, masters)?;
    let fd = recv.as_raw_fd();
    let mut command = crate::child_env::command(exe);
    command.arg("--pty-host").arg(endpoint).arg("--handover").arg(fd.to_string());
    if unsafe { libc::fcntl(fd,libc::F_SETFD,0) } < 0 { return Err(io::Error::last_os_error()); }
    Err(command.exec())
}

#[cfg(test)]
#[path = "../test/handover.rs"]
mod tests;
