use crate::err;
use aster_platform::{PlatformError, Pty, SpawnRequest, Spawned};
use std::ffi::c_void;
use std::io::{PipeReader, PipeWriter};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::{Arc, Mutex};
use windows::core::{PCWSTR, PWSTR};
use windows_core::Owned;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Console::{COORD, HPCON};
use crate::console_api::LiveConsole;
use windows::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, InitializeProcThreadAttributeList, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

const INHERIT_CURSOR: u32 = 0x1;
const RESIZE_QUIRK: u32 = 0x2;

struct Starting<I, O, C> {
    input: I,
    output: O,
    console: C,
}

impl<I, O, C> Starting<I, O, C> {
    fn launch<P, T, E>(self, launch: impl FnOnce(&C) -> Result<P, E>, bind: impl FnOnce(C, P) -> T) -> Result<Starting<I, O, T>, E> {
        let process = launch(&self.console)?;
        Ok(Starting { input: self.input, output: self.output, console: bind(self.console, process) })
    }
}

struct Inner {
    console: Mutex<Option<LiveConsole>>,
    signal: crate::resize::Signal,
    process: OwnedHandle,
    pid: u32,
}

fn close<T>(slot: &Mutex<Option<T>>) {
    let console = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    drop(console);
}

impl Inner {
    fn process(&self) -> HANDLE { HANDLE(self.process.as_raw_handle()) }

    fn close_console(&self) {
        self.signal.stop();
        close(&self.console);
    }
}

impl Drop for Inner {
    fn drop(&mut self) { self.close_console(); }
}

struct ConPty(Arc<Inner>);

impl Drop for ConPty {
    fn drop(&mut self) { self.0.signal.stop(); }
}

impl Pty for ConPty {
    fn batch_keys(&self) -> bool { true }
    fn output_may_stay_open(&self) -> bool { true }
    fn repaints_on_resize(&self) -> bool { true }

    fn resize(&self, cols: u16, rows: u16) { self.0.signal.resize(cols, rows, false); }

    fn force_resize(&self, cols: u16, rows: u16) { self.0.signal.resize(cols, rows, true); }

    fn kill(&self) {
        unsafe {
            let _ = TerminateProcess(self.0.process(), 1);
        }
    }

    fn pid(&self) -> u32 {
        self.0.pid
    }
}

pub fn quote_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 2);
    crate::arguments::append_arg(&mut out, arg, crate::arguments::QuoteMode::IfNeeded);
    out
}

pub fn command_line(command: &str, args: &[String]) -> String {
    crate::arguments::join(std::iter::once(command).chain(args.iter().map(String::as_str)), crate::arguments::QuoteMode::IfNeeded)
}

fn environment(overrides: &[(String, String)], local: Option<&aster_core::environment::LocalEnvironment>) -> Vec<u16> {
    let mut inherited: aster_core::environment::Variables = std::env::vars_os()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())).collect();
    if local.is_some_and(|spec| spec.refresh) {
        inherited = crate::environment::refresh(inherited);
    }
    inherited.retain(|key, _| !key.eq_ignore_ascii_case("TERM_PROGRAM") && !key.eq_ignore_ascii_case("TERM_PROGRAM_VERSION"));
    let vars = if let Some(spec) = local {
        spec.apply(inherited, overrides, true)
    } else {
        for (key, value) in overrides {
            inherited.retain(|name, _| !name.eq_ignore_ascii_case(key));
            inherited.insert(key.clone(), value.clone());
        }
        inherited
    };
    let mut vars: Vec<_> = vars.into_iter().collect();
    vars.sort_by_key(|(key, _)| key.to_uppercase());
    let mut block: Vec<u16> = Vec::new();
    for (key, value) in vars {
        block.extend(format!("{key}={value}").encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

fn pipe() -> Result<(PipeReader, PipeWriter), PlatformError> {
    std::io::pipe().map_err(|error| err(error.into()))
}

pub fn console_backend(enabled: bool) -> Result<&'static str, PlatformError> {
    let (read, write) = pipe()?;
    let (out_read, out_write) = pipe()?;
    let api = LiveConsole::create(enabled, COORD { X: 80, Y: 24 }, HANDLE(read.as_raw_handle()), HANDLE(out_write.as_raw_handle()), 0).map_err(err)?;
    drop((read, write, out_read, out_write));
    Ok(if api.bundled() { "bundled" } else { "system" })
}

fn console_size(cols: u16, rows: u16) -> COORD {
    COORD { X: cols.clamp(1, i16::MAX as u16) as i16, Y: rows.clamp(1, i16::MAX as u16) as i16 }
}

fn launch_cwd(path: &std::path::Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn validate_launch(req: &SpawnRequest) -> Result<(), PlatformError> {
    let invalid = |key: &str, value: &str| key.is_empty() || key.contains(['=', '\0']) || value.contains('\0');
    if req.command.contains('\0') || req.args.iter().any(|arg| arg.contains('\0'))
        || req.cwd.as_ref().is_some_and(|dir| dir.as_os_str().as_encoded_bytes().contains(&0))
        || req.env.iter().any(|(key, value)| invalid(key, value))
        || req.local_environment.as_ref().is_some_and(|spec| spec.global.iter().chain(&spec.profile).any(|(key, value)| invalid(key, value))) {
        return Err(PlatformError::new(-1, "invalid process arguments or environment"));
    }
    Ok(())
}

pub fn spawn(req: &SpawnRequest) -> Result<Spawned, PlatformError> {
    validate_launch(req)?;
    with_console(!req.system_console, |enabled| spawn_once(req, enabled))
}

fn with_console<T>(enabled: bool, mut attempt: impl FnMut(bool) -> Result<T, LaunchError>) -> Result<T, PlatformError> {
    match attempt(enabled) {
        Err(error) if enabled && error.bundled_process => {
            tracing::warn!(code = error.source.code, "bundled console process launch failed, retrying with the system console");
            attempt(false).map_err(|error| error.source)
        }
        result => result.map_err(|error| error.source),
    }
}

struct LaunchError {
    source: PlatformError,
    bundled_process: bool,
}

impl From<PlatformError> for LaunchError {
    fn from(source: PlatformError) -> Self { Self { source, bundled_process: false } }
}

fn spawn_once(req: &SpawnRequest, enabled: bool) -> Result<Spawned, LaunchError> {
    unsafe {
        let (in_read, in_write) = pipe()?;
        let (out_read, out_write) = pipe()?;
        let size = console_size(req.cols, req.rows);
        let console = aster_platform::spawn_lock::exclusive(|| LiveConsole::create(enabled, size, HANDLE(in_read.as_raw_handle()), HANDLE(out_write.as_raw_handle()), INHERIT_CURSOR | RESIZE_QUIRK)).map_err(err)?;
        drop((in_read, out_write));
        let starting = Starting { input: in_write, output: out_read, console };
        let startup = crate::shells::startup(req);
        let request = startup.as_ref().map_or(req, |(request, _)| request);
        let starting = starting.launch(
            |console| launch(request, console.handle(), console.bundled()),
            |console, (process, pid)| Arc::new(Inner { console: Mutex::new(Some(console)), signal: Default::default(), process, pid }),
        )?;
        let worker = starting.console.clone();
        let started = std::thread::Builder::new().name("aster-conpty-resize".into()).spawn(move || {
            let _ = worker.signal.run(|cols, rows| {
                let console = worker.console.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(console) = console.as_ref() { console.resize(console_size(cols, rows)); }
                Ok(())
            });
        });
        if let Err(error) = started {
            let _ = TerminateProcess(starting.console.process(), 1);
            return Err(PlatformError::new(-1, error.to_string()).into());
        }
        let Starting { input: in_write, output: out_read, console: inner } = starting;
        let waiter = inner.clone();
        let wait = Box::new(move || {
            let _startup = startup;
            let code = if WaitForSingleObject(waiter.process(), INFINITE) == WAIT_OBJECT_0 {
                let mut code = 0u32;
                GetExitCodeProcess(waiter.process(), &mut code).ok().map(|_| code)
            } else {
                None
            };
            waiter.close_console();
            code
        });
        Ok(Spawned { pty: Box::new(ConPty(inner)), reader: Box::new(out_read), writer: Box::new(in_write), raw: None, wait })
    }
}

unsafe fn launch(req: &SpawnRequest, pcon: HPCON, bundled: bool) -> Result<(OwnedHandle, u32), LaunchError> {
    let mut size = 0usize;
    let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
    let mut attrs = vec![0usize; size.div_ceil(size_of::<usize>())];
    let list = LPPROC_THREAD_ATTRIBUTE_LIST(attrs.as_mut_ptr() as *mut c_void);
    InitializeProcThreadAttributeList(Some(list), 1, None, &mut size).map_err(err)?;
    let list = Owned::new(list);
    UpdateProcThreadAttribute(*list, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize, Some(pcon.0 as *const c_void), size_of::<HPCON>(), None, None).map_err(err)?;
    let mut si = STARTUPINFOEXW::default();
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.lpAttributeList = *list;
    let mut cmd: Vec<u16> = command_line(&req.command, &req.args).encode_utf16().chain([0]).collect();
    let env = environment(&req.env, req.local_environment.as_deref());
    let cwd = req.cwd.as_deref().filter(|path| path.is_dir()).map(launch_cwd);
    let mut pi = PROCESS_INFORMATION::default();
    CreateProcessW(
        PCWSTR::null(),
        Some(PWSTR(cmd.as_mut_ptr())),
        None,
        None,
        false,
        EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
        Some(env.as_ptr() as *const c_void),
        cwd.as_ref().map_or(PCWSTR::null(), |c| PCWSTR(c.as_ptr())),
        &si.StartupInfo,
        &mut pi,
    )
    .map_err(|e| LaunchError { source: PlatformError::new(e.code().0 as i64, format!("cannot start {}: {}", req.command, e.message())), bundled_process: bundled })?;
    drop(Owned::new(pi.hThread));
    Ok((OwnedHandle::from_raw_handle(pi.hProcess.0), pi.dwProcessId))
}

#[cfg(test)]
#[path = "../test/conpty.rs"]
mod tests;
