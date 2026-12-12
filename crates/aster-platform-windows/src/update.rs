use crate::err;
use aster_platform::PlatformError;
use std::ffi::c_void;
use std::io::Write;
use std::path::Path;
use std::time::Duration;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WIN32_ERROR};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};
use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

const TIMEOUT_MS: i32 = 30_000;
const CHUNK: usize = 64 * 1024;

struct Handle(*mut c_void);

impl Handle {
    fn new(h: *mut c_void, what: &str) -> Result<Self, PlatformError> {
        if h.is_null() {
            return Err(last(what));
        }
        Ok(Self(h))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn last(what: &str) -> PlatformError {
    let e = windows::core::Error::from_thread();
    PlatformError::new(e.code().0 as i64, format!("{what}: {}", e.message()))
}

fn context(what: &str) -> impl Fn(windows::core::Error) -> PlatformError + '_ {
    move |e| {
        let mut p = err(e);
        p.message = format!("{what}: {}", p.message);
        p
    }
}

fn query_number(request: &Handle, info: u32) -> Option<u64> {
    let mut text = [0u16; 32];
    let mut len = std::mem::size_of_val(&text) as u32;
    unsafe { WinHttpQueryHeaders(request.0, info, PCWSTR::null(), Some(text.as_mut_ptr() as *mut c_void), &mut len, std::ptr::null_mut()) }.ok()?;
    String::from_utf16_lossy(&text[..len as usize / 2]).trim().parse().ok()
}

fn cancelled() -> PlatformError {
    PlatformError::new(-1, "cancelled")
}

fn check_download(received: u64, total: Option<u64>, elapsed: Duration) -> Result<(), PlatformError> {
    const LIMIT: u64 = 256 << 20;
    if received > LIMIT || total.is_some_and(|size| size > LIMIT || received > size) {
        return Err(PlatformError::new(-1, "invalid download size"));
    }
    if elapsed > Duration::from_secs(600) { return Err(PlatformError::new(-1, "download timed out")); }
    Ok(())
}

pub(crate) fn download(url: &str, out: &mut dyn Write, progress: &mut dyn FnMut(u64, Option<u64>) -> bool) -> Result<(), PlatformError> {
    let started = std::time::Instant::now();
    let endpoint = aster_platform::http::validate("GET", url, &[], &[]).map_err(|_| PlatformError::new(-1, "invalid https address"))?;
    let host = endpoint.host;
    let agent = HSTRING::from(format!("Aster/{}", env!("CARGO_PKG_VERSION")));
    let session = Handle::new(unsafe { WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0) }, "WinHttpOpen")?;
    unsafe { WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS) }.map_err(context("WinHttpSetTimeouts"))?;
    let connection = Handle::new(unsafe { WinHttpConnect(session.0, &HSTRING::from(host), endpoint.port, 0) }, host)?;
    let request = Handle::new(unsafe { WinHttpOpenRequest(connection.0, &HSTRING::from("GET"), &HSTRING::from(endpoint.resource.as_str()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE) }, url)?;
    unsafe { WinHttpSendRequest(request.0, None, None, 0, 0, 0) }.map_err(context(host))?;
    unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) }.map_err(context(host))?;
    let status = query_number(&request, WINHTTP_QUERY_STATUS_CODE).unwrap_or(0);
    if status != 200 {
        return Err(PlatformError::new(status as i64, format!("{url}: HTTP {status}")));
    }
    let total = query_number(&request, WINHTTP_QUERY_CONTENT_LENGTH);
    check_download(0, total, started.elapsed())?;
    let mut buf = vec![0u8; CHUNK];
    let mut received = 0u64;
    if !progress(0, total) {
        return Err(cancelled());
    }
    loop {
        let mut read = 0u32;
        unsafe { WinHttpReadData(request.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut read) }.map_err(context(host))?;
        received += u64::from(read);
        check_download(received, total, started.elapsed())?;
        if read == 0 { break; }
        out.write_all(&buf[..read as usize]).map_err(|e| PlatformError::new(-1, e.to_string()))?;
        if !progress(received, total) {
            return Err(cancelled());
        }
    }
    if total.is_some_and(|t| t != received) {
        return Err(PlatformError::new(-1, format!("{url}: the connection closed after {received} bytes")));
    }
    Ok(())
}

pub(crate) fn http_request(method: &str, url: &str, headers: &[(String, String)], body: &[u8]) -> Result<aster_platform::http::Response, PlatformError> {
    use aster_platform::http::{validate, MAX_RESPONSE};
    let ep = validate(method, url, headers, body)?;
    let agent = HSTRING::from(format!("Aster/{}", env!("CARGO_PKG_VERSION")));
    let session = Handle::new(unsafe { WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0) }, "WinHttpOpen")?;
    unsafe { WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS) }.map_err(context("WinHttpSetTimeouts"))?;
    let conn = Handle::new(unsafe { WinHttpConnect(session.0, &HSTRING::from(ep.host), ep.port, 0) }, ep.host)?;
    let req = Handle::new(unsafe { WinHttpOpenRequest(conn.0, &HSTRING::from(method), &HSTRING::from(ep.resource), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE) }, ep.host)?;
    let disable = WINHTTP_DISABLE_REDIRECTS;
    unsafe { WinHttpSetOption(Some(req.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&disable.to_ne_bytes())) }.map_err(context(ep.host))?;
    let mut fields = String::new();
    for (name, value) in headers { fields.push_str(&format!("{name}: {value}\r\n")); }
    let fields = fields.encode_utf16().collect::<Vec<_>>();
    unsafe { WinHttpSendRequest(req.0, Some(&fields), (!body.is_empty()).then_some(body.as_ptr().cast()), body.len() as u32, body.len() as u32, 0) }.map_err(context(ep.host))?;
    unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) }.map_err(context(ep.host))?;
    let status = query_number(&req, WINHTTP_QUERY_STATUS_CODE).ok_or_else(|| PlatformError::new(-1, "Missing HTTP status"))? as u16;
    let mut raw = vec![0u16; 32768];
    let mut size = (raw.len() * 2) as u32;
    unsafe { WinHttpQueryHeaders(req.0, WINHTTP_QUERY_RAW_HEADERS_CRLF, PCWSTR::null(), Some(raw.as_mut_ptr().cast()), &mut size, std::ptr::null_mut()) }.map_err(context(ep.host))?;
    let raw = String::from_utf16_lossy(&raw[..size as usize / 2]);
    let received = raw.lines().skip(1).filter_map(|line| line.split_once(':')).map(|(k,v)| (k.trim().into(), v.trim().into())).collect();
    let mut data = Vec::new();
    let mut chunk = vec![0u8; CHUNK];
    loop {
        let mut read = 0;
        unsafe { WinHttpReadData(req.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read) }.map_err(context(ep.host))?;
        if read == 0 { break; }
        if data.len() + read as usize > MAX_RESPONSE { return Err(PlatformError::new(-1, "HTTPS response too large")); }
        data.extend_from_slice(&chunk[..read as usize]);
    }
    Ok((status, received, data))
}

pub(crate) fn wait_exit(pid: u32, limit: Duration) {
    let Ok(process) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else { return };
    unsafe {
        WaitForSingleObject(process, limit.as_millis().min(u32::MAX as u128) as u32);
        let _ = CloseHandle(process);
    }
}

pub(crate) fn command_line(args: &[String]) -> String {
    let mut out = String::new();
    for a in args {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push('"');
        let mut slashes = 0;
        for c in a.chars() {
            match c {
                '\\' => slashes += 1,
                '"' => {
                    out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                    slashes = 0;
                }
                _ => {
                    out.extend(std::iter::repeat_n('\\', slashes));
                    slashes = 0;
                }
            }
            if c != '\\' {
                out.push(c);
            }
        }
        out.extend(std::iter::repeat_n('\\', slashes * 2));
        out.push('"');
    }
    out
}

pub(crate) fn run_elevated(args: &[String]) -> Result<u32, PlatformError> {
    let exe = std::env::current_exe().map_err(|e| PlatformError::new(-1, e.to_string()))?;
    let file = HSTRING::from(exe.as_os_str());
    let params = HSTRING::from(command_line(args));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        return Err(match WIN32_ERROR::from_error(&e) {
            Some(ERROR_CANCELLED) => PlatformError::new(i64::from(ERROR_CANCELLED.0), "cancelled"),
            _ => err(e),
        });
    }
    wait_for_exit(info.hProcess)
}

fn wait_for_exit(process: windows::Win32::Foundation::HANDLE) -> Result<u32, PlatformError> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows::Win32::Foundation::{WAIT_FAILED, WAIT_OBJECT_0};
    if process.is_invalid() { return Err(PlatformError::new(-1, "missing process handle")); }
    let _owned = unsafe { OwnedHandle::from_raw_handle(process.0) };
    let mut code = 0;
    unsafe {
        match WaitForSingleObject(process, INFINITE) {
            WAIT_OBJECT_0 => GetExitCodeProcess(process, &mut code).map_err(err)?,
            WAIT_FAILED => return Err(err(windows::core::Error::from_thread())),
            _ => return Err(PlatformError::new(-1, "unexpected process wait result")),
        }
    }
    Ok(code)
}

pub(crate) fn delete_at_reboot(path: &Path) {
    let wide = HSTRING::from(path.as_os_str());
    if let Err(e) = unsafe { MoveFileExW(PCWSTR(wide.as_ptr()), PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT) } {
        tracing::warn!("cannot schedule {} for removal at restart: {e}", path.display());
    }
}

#[cfg(test)]
#[path = "../test/update.rs"]
mod tests;
