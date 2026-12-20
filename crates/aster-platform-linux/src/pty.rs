use aster_platform::{PlatformError, Pty, SpawnRequest, Spawned};
use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::time::Duration;
use std::sync::Arc;

const TERM_AFTER: Duration = Duration::from_secs(1);
const KILL_AFTER: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const WRITE_CHUNK: usize = 4096;
const UNBLOCK_ATTEMPTS: usize = 60;

fn hang_up(mut signal: impl FnMut(libc::c_int)) {
    signal(libc::SIGHUP);
    signal(libc::SIGCONT);
}

fn escalate(mut alive: impl FnMut() -> bool, mut signal: impl FnMut(libc::c_int), mut sleep: impl FnMut(Duration)) {
    for (delay, next_signal) in [(TERM_AFTER, libc::SIGTERM), (KILL_AFTER, libc::SIGKILL)] {
        let mut remaining = delay;
        loop {
            if !alive() {
                return;
            }
            if remaining.is_zero() {
                break;
            }
            let interval = remaining.min(POLL_INTERVAL);
            sleep(interval);
            remaining -= interval;
        }
        signal(next_signal);
    }
}

fn last_error(what: &str) -> PlatformError {
    let e = std::io::Error::last_os_error();
    PlatformError::new(e.raw_os_error().unwrap_or(-1) as i64, format!("{what}: {e}"))
}

fn winsize(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize { ws_row: rows.max(1), ws_col: cols.max(1), ws_xpixel: 0, ws_ypixel: 0 }
}

struct ChildGroup {
    pid: libc::pid_t,
    reaped: std::sync::Mutex<bool>,
}

impl ChildGroup {
    fn new(pid: libc::pid_t) -> Arc<Self> {
        Arc::new(Self { pid, reaped: std::sync::Mutex::new(false) })
    }

    fn signal(&self, signal: libc::c_int) -> bool {
        let reaped = self.reaped.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        !*reaped && unsafe { libc::kill(-self.pid, signal) } == 0
    }

    fn wait(&self) -> Option<u32> {
        let exited = retry_interrupted(|| {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            unsafe { libc::waitid(libc::P_PID, self.pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) }
        });
        let mut reaped = self.reaped.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut status = 0;
        let collected = exited && retry_interrupted(|| unsafe { libc::waitpid(self.pid, &mut status, 0) });
        *reaped = true;
        if !collected {
            None
        } else if libc::WIFEXITED(status) {
            Some(libc::WEXITSTATUS(status) as u32)
        } else {
            Some(128 + libc::WTERMSIG(status) as u32)
        }
    }
}

fn retry_interrupted(mut call: impl FnMut() -> libc::c_int) -> bool {
    loop {
        if call() >= 0 { return true; }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) { return false; }
    }
}

#[derive(Default)]
struct WriteStop {
    stopping: std::sync::atomic::AtomicBool,
    writing: std::sync::atomic::AtomicBool,
}

impl WriteStop {
    fn stop(&self, master: &File, mut sleep: impl FnMut(Duration)) {
        use std::sync::atomic::Ordering::SeqCst;
        self.stopping.store(true, SeqCst);
        for _ in 0..UNBLOCK_ATTEMPTS {
            if !self.writing.load(SeqCst) { return; }
            flush_unread_input(master);
            sleep(POLL_INTERVAL);
        }
    }
}

fn flush_unread_input(master: &File) {
    let peer = unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCGPTPEER, libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if peer < 0 { return; }
    let peer = unsafe { OwnedFd::from_raw_fd(peer) };
    unsafe { libc::tcflush(peer.as_raw_fd(), libc::TCIFLUSH); }
}

struct MasterWriter {
    master: Arc<File>,
    stop: Arc<WriteStop>,
}

impl std::io::Write for MasterWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        use std::sync::atomic::Ordering::SeqCst;
        self.stop.writing.store(true, SeqCst);
        let result = if self.stop.stopping.load(SeqCst) {
            Err(std::io::ErrorKind::BrokenPipe.into())
        } else {
            (&*self.master).write(&bytes[..bytes.len().min(WRITE_CHUNK)])
        };
        self.stop.writing.store(false, SeqCst);
        match result {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted && self.stop.stopping.load(SeqCst) => Err(std::io::ErrorKind::BrokenPipe.into()),
            result => result,
        }
    }

    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

struct UnixPty {
    master: Arc<File>,
    wake: Option<File>,
    startup: Option<Arc<crate::shells::ShellStartup>>,
    child: Arc<ChildGroup>,
    writes: Arc<WriteStop>,
}

impl Pty for UnixPty {
    fn batch_keys(&self) -> bool { true }
    fn output_may_stay_open(&self) -> bool { true }
    fn handover_master(&self) -> Option<File> { self.wake.as_ref()?; self.master.try_clone().ok() }

    fn handover_startup(&self) -> Option<&std::path::Path> { self.startup.as_ref().map(|s| s.path()) }

    fn wake_host_reader(&self) {
        use std::io::Write;
        if let Some(mut wake) = self.wake.as_ref() { let _ = wake.write(&1u64.to_ne_bytes()); }
    }

    fn host_readable(&self) -> std::io::Result<bool> {
        use std::io::Read;
        let Some(mut wake) = self.wake.as_ref() else {
            let [ready] = crate::poll::poll([(self.master.as_fd(), libc::POLLIN)], 200)?;
            return Ok(ready != 0);
        };
        let [ready, stopped] = crate::poll::poll([(self.master.as_fd(), libc::POLLIN), (wake.as_fd(), libc::POLLIN)], -1)?;
        if stopped != 0 { let mut value = [0;8]; wake.read_exact(&mut value)?; return Ok(false); }
        Ok(ready != 0)
    }

    fn resize(&self, cols: u16, rows: u16) {
        let ws = winsize(cols, rows);
        unsafe {
            libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws);
        }
    }

    fn kill(&self) {
        hang_up(|sig| { self.child.signal(sig); });
        let child = self.child.clone();
        let (master, writes) = (self.master.clone(), self.writes.clone());
        let reaper = std::thread::Builder::new().name("aster-pty-reaper".into()).spawn(move || {
            writes.stop(&master, std::thread::sleep);
            escalate(|| child.signal(0), |sig| { child.signal(sig); }, std::thread::sleep);
        });
        if reaper.is_err() {
            self.writes.stop(&self.master, |_| {});
            self.child.signal(libc::SIGKILL);
        }
    }

    fn pid(&self) -> u32 {
        self.child.pid as u32
    }
}

pub fn environment(overrides: &[(String, String)]) -> Vec<CString> {
    let mut vars: Vec<(Vec<u8>, Vec<u8>)> = crate::child_env::inherited().filter(|(k, _)| !matches!(k.as_bytes(), b"TERM_PROGRAM" | b"TERM_PROGRAM_VERSION"))
        .map(|(k, v)| (k.as_bytes().to_vec(), v.as_bytes().to_vec())).collect();
    for (k, v) in overrides {
        vars.retain(|(name, _)| name != k.as_bytes());
        vars.push((k.as_bytes().to_vec(), v.as_bytes().to_vec()));
    }
    vars.into_iter()
        .filter_map(|(mut k, v)| {
            k.push(b'=');
            k.extend_from_slice(&v);
            CString::new(k).ok()
        })
        .collect()
}

fn cstr(s: &str) -> Result<CString, PlatformError> {
    CString::new(s).map_err(|_| PlatformError::new(-1, "argument contains a NUL byte"))
}

fn open_pty(path: &std::ffi::CStr, flags: libc::c_int, operation: &str) -> Result<OwnedFd, PlatformError> {
    let fd = unsafe { libc::open(path.as_ptr(), flags) };
    if fd < 0 { return Err(last_error(operation)); }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn open_pair(ws: &libc::winsize) -> Result<(OwnedFd, OwnedFd), PlatformError> {
    let flags = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
    let master = open_pty(c"/dev/ptmx", flags, "open master")?;
    let fd = master.as_raw_fd();
    if unsafe { libc::grantpt(fd) } != 0 || unsafe { libc::unlockpt(fd) } != 0 {
        return Err(last_error("unlock PTY"));
    }
    let peer = unsafe { libc::ioctl(fd, libc::TIOCGPTPEER, flags) };
    let slave = if peer >= 0 {
        unsafe { OwnedFd::from_raw_fd(peer) }
    } else {
        let error = std::io::Error::last_os_error();
        if !matches!(error.raw_os_error(), Some(libc::EINVAL | libc::ENOTTY)) {
            return Err(PlatformError::new(error.raw_os_error().unwrap_or(-1) as i64, format!("open slave: {error}")));
        }
        let mut path = [0; 128];
        let rc = unsafe { libc::ptsname_r(fd, path.as_mut_ptr(), path.len()) };
        if rc != 0 { return Err(PlatformError::new(rc as i64, "cannot locate PTY")); }
        let path = unsafe { std::ffi::CStr::from_ptr(path.as_ptr()) };
        open_pty(path, flags, "open slave")?
    };
    if unsafe { libc::ioctl(slave.as_raw_fd(), libc::TIOCSWINSZ, ws) } < 0 { return Err(last_error("PTY size")); }
    Ok((master, slave))
}

fn candidates(program: &CString, env: &[CString]) -> Vec<CString> {
    if program.as_bytes().len() > libc::PATH_MAX as usize { return Vec::new(); }
    if program.as_bytes().contains(&b'/') { return vec![program.clone()]; }
    let path = env.iter().find_map(|v| v.as_bytes().strip_prefix(b"PATH=")).unwrap_or(b"/bin:/usr/bin");
    path.split(|&b| b == b':').filter_map(|dir| {
        if dir.is_empty() { return Some(program.clone()); }
        CString::new([dir, b"/", program.as_bytes()].concat()).ok()
    }).collect()
}

fn confirm_exec(mut reader: std::io::PipeReader, pid: libc::pid_t) -> Result<(), PlatformError> {
    use std::io::Read;
    let mut bytes = Vec::new();
    let result = reader.read_to_end(&mut bytes);
    if result.is_ok() && bytes.is_empty() { return Ok(()); }
    if result.is_err() { unsafe { libc::kill(pid, libc::SIGKILL); } }
    while unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) } < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {}
    let code = result.err().and_then(|e| e.raw_os_error()).or_else(|| bytes.try_into().ok().map(i32::from_ne_bytes)).unwrap_or(libc::EIO);
    Err(PlatformError::new(code as i64, format!("exec: {}", std::io::Error::from_raw_os_error(code))))
}

pub fn spawn(req: &SpawnRequest) -> Result<Spawned, PlatformError> {
    let program = cstr(&req.command)?;
    let mut env = if let Some(spec) = &req.local_environment {
        let inherited = crate::child_env::inherited().filter(|(key, _)| !matches!(key.as_bytes(), b"TERM_PROGRAM" | b"TERM_PROGRAM_VERSION"))
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?))).collect();
        let vars: Vec<_> = spec.apply(inherited, &req.env, false).into_iter().collect();
        environment(&vars)
    } else {
        environment(&req.env)
    };
    let mut args = req.args.clone();
    let startup = crate::shells::startup(req, &mut args, &mut env);
    let mut argv: Vec<CString> = vec![program.clone()];
    for a in &args {
        argv.push(cstr(a)?);
    }
    let argv_ptrs: Vec<*const libc::c_char> = argv.iter().map(|a| a.as_ptr()).chain(std::iter::once(std::ptr::null())).collect();
    let env_ptrs: Vec<*const libc::c_char> = env.iter().map(|e| e.as_ptr()).chain(std::iter::once(std::ptr::null())).collect();
    let cwd = req.cwd.as_ref().filter(|p| p.is_dir()).and_then(|p| CString::new(p.as_os_str().as_bytes()).ok());
    let paths = candidates(&program, &env);
    let mut script = vec![c"/bin/sh".as_ptr(), std::ptr::null()];
    script.extend_from_slice(&argv_ptrs[1..]);
    let (reader, writer) = std::io::pipe().map_err(|e| PlatformError::new(-1, e.to_string()))?;
    let (master, slave) = open_pair(&winsize(req.cols, req.rows))?;
    let pid = unsafe { libc::fork() };
    if pid < 0 { return Err(last_error("fork")); }
    if pid == 0 {
        unsafe {
            let slave = slave.as_raw_fd();
            let fail = |code: i32| -> ! {
                let bytes = code.to_ne_bytes();
                while libc::write(writer.as_raw_fd(), bytes.as_ptr().cast(), bytes.len()) < 0 && *libc::__errno_location() == libc::EINTR {}
                libc::_exit(127);
            };
            let check = |rc: i32| { if rc < 0 { fail(*libc::__errno_location()); } };
            check(libc::setsid());
            check(libc::ioctl(slave, libc::TIOCSCTTY, 0));
            for fd in 0..=2 { check(libc::dup2(slave, fd)); }
            if slave > 2 { libc::close(slave); }
            for sig in [libc::SIGCHLD, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGHUP, libc::SIGPIPE, libc::SIGALRM, libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU] {
                if libc::signal(sig, libc::SIG_DFL) == libc::SIG_ERR { fail(*libc::__errno_location()); }
            }
            let mut empty: libc::sigset_t = std::mem::zeroed();
            check(libc::sigemptyset(&mut empty));
            check(libc::sigprocmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut()));
            if let Some(dir) = &cwd { check(libc::chdir(dir.as_ptr())); }
            let mut error = libc::ENOENT;
            for path in &paths {
                libc::execve(path.as_ptr(), argv_ptrs.as_ptr(), env_ptrs.as_ptr());
                match *libc::__errno_location() {
                    libc::ENOENT | libc::ENOTDIR => {}
                    libc::EACCES => error = libc::EACCES,
                    libc::ENOEXEC => {
                        script[1] = path.as_ptr();
                        libc::execve(script[0], script.as_ptr(), env_ptrs.as_ptr());
                        fail(*libc::__errno_location());
                    }
                    code => fail(code),
                }
            }
            fail(error);
        }
    }
    drop(slave);
    drop(writer);
    confirm_exec(reader, pid)?;
    Ok(attach(master,pid,startup.map(Arc::new)))
}

fn parent_pid(stat: &[u8]) -> Option<u32> {
    let end = stat.iter().rposition(|&b| b == b')')?;
    let field = stat[end + 1..].split(u8::is_ascii_whitespace).filter(|s| !s.is_empty()).nth(1)?;
    if !field.iter().all(u8::is_ascii_digit) { return None; }
    std::str::from_utf8(field).ok()?.parse().ok()
}

pub(crate) fn adopt(master: File,pid: u32,startup: &str) -> std::io::Result<Spawned> {
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData,"invalid inherited pseudo terminal");
    let mut index: libc::c_uint = 0;
    if pid <= 1 || pid > i32::MAX as u32 || unsafe { libc::ioctl(master.as_raw_fd(),libc::TIOCGPTN,&mut index) } < 0 { return Err(bad()); }
    let stat = std::fs::read(format!("/proc/{pid}/stat"))?;
    if parent_pid(&stat) != Some(std::process::id()) { return Err(bad()); }
    let setup = match crate::shells::ShellStartup::recover(startup) {
        Ok(value) => value.map(Arc::new),
        Err(error) => {
            tracing::warn!(pid, %error, "could not recover shell startup files");
            None
        }
    };
    Ok(attach(master.into(),pid as i32,setup))
}

fn attach(master: OwnedFd,pid: libc::pid_t,startup: Option<Arc<crate::shells::ShellStartup>>) -> Spawned {
    let wake = unsafe { libc::eventfd(0,libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    let wake = (wake >= 0).then(|| unsafe { File::from_raw_fd(wake) });
    let cleanup = startup.clone();
    let master = Arc::new(File::from(master));
    let child = ChildGroup::new(pid);
    let writes = Arc::new(WriteStop::default());
    let writer = MasterWriter { master: master.clone(), stop: writes.clone() };
    let waiter = child.clone();
    let wait = Box::new(move || {
        let _startup = cleanup;
        waiter.wait()
    });
    Spawned { reader: Box::new(master.clone()), writer: Box::new(writer), pty: Box::new(UnixPty { master,wake,startup,child,writes }), raw: None, wait }
}

#[cfg(test)]
#[path = "../test/pty.rs"]
mod tests;
