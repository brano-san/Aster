use crate::err;
use aster_platform::{http::Download, PlatformError};
use std::ffi::c_void;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, WIN32_ERROR};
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

fn status_code(value: Option<u64>) -> Option<u16> {
    value.and_then(|code| u16::try_from(code).ok())
}

fn check_deadline(elapsed: Duration) -> Result<(), PlatformError> {
    if elapsed > Duration::from_secs(600) { return Err(PlatformError::new(-1, "download timed out")); }
    Ok(())
}

struct Callback {
    events: std::sync::mpsc::Sender<(u32, u32)>,
    _storage: Vec<u8>,
    _payload: Vec<u8>,
}

unsafe extern "system" fn download_status(_: *mut c_void, context: usize, event: u32, info: *mut c_void, len: u32) {
    if context == 0 { return; }
    let pointer = context as *mut Callback;
    if event == WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING {
        unsafe { drop(Box::from_raw(pointer)); }
        return;
    }
    let value = if event == WINHTTP_CALLBACK_STATUS_REQUEST_ERROR {
        if info.is_null() || (len as usize) < size_of::<WINHTTP_ASYNC_RESULT>() {
            windows::Win32::Foundation::ERROR_INVALID_DATA.0
        } else {
            unsafe { info.cast::<WINHTTP_ASYNC_RESULT>().read_unaligned().dwError }
        }
    } else { len };
    let _ = unsafe { &*pointer }.events.send((event, value));
}

struct AsyncRequest {
    request: Handle,
    readable: bool,
    payload_len: u32,
    events: std::sync::mpsc::Receiver<(u32, u32)>,
    buffer: *mut u8,
    payload: *const u8,
    context: usize,
}

impl AsyncRequest {
    fn new(request: Handle, body: Vec<u8>) -> Result<Self, PlatformError> {
        let payload_len = u32::try_from(body.len()).map_err(|_| PlatformError::new(-1, "request body too large"))?;
        let payload = body.as_ptr();
        let (events, rx) = std::sync::mpsc::channel();
        let mut storage = vec![0; CHUNK];
        let buffer = storage.as_mut_ptr();
        let flags = WINHTTP_CALLBACK_STATUS_SENDREQUEST_COMPLETE | WINHTTP_CALLBACK_STATUS_HEADERS_AVAILABLE |
            WINHTTP_CALLBACK_STATUS_READ_COMPLETE | WINHTTP_CALLBACK_STATUS_REQUEST_ERROR | WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING;
        let old = unsafe { WinHttpSetStatusCallback(request.0, Some(download_status), flags, 0) };
        if old.is_some_and(|callback| callback as usize == usize::MAX) { return Err(last("request callback")); }
        let pointer = Box::into_raw(Box::new(Callback { events, _storage: storage, _payload: body }));
        let value = pointer as usize;
        if let Err(error) = unsafe { WinHttpSetOption(Some(request.0), WINHTTP_OPTION_CONTEXT_VALUE, Some(&value.to_ne_bytes())) } {
            unsafe { drop(Box::from_raw(pointer)); }
            return Err(context("request context")(error));
        }
        Ok(Self { request, readable: false, events: rx, buffer, payload, payload_len, context: value })
    }

    fn send_headers(mut self, host: &str, fields: Option<&[u16]>, transfer: &mut Download<'_>, started: Instant) -> Result<Self, PlatformError> {
        let payload = (self.payload_len != 0).then_some(self.payload.cast());
        unsafe { WinHttpSendRequest(self.request.0, fields, payload, self.payload_len, self.payload_len, self.context) }.map_err(context(host))?;
        self.wait(WINHTTP_CALLBACK_STATUS_SENDREQUEST_COMPLETE, transfer, started)?;
        unsafe { WinHttpReceiveResponse(self.request.0, std::ptr::null_mut()) }.map_err(context(host))?;
        self.wait(WINHTTP_CALLBACK_STATUS_HEADERS_AVAILABLE, transfer, started)?;
        self.readable = true;
        Ok(self)
    }

    fn read_chunk(&mut self, host: &str, transfer: &mut Download<'_>, started: Instant) -> Result<&[u8], PlatformError> {
        if !std::mem::take(&mut self.readable) { return Err(PlatformError::new(-1, "request no longer readable")); }
        unsafe { WinHttpReadData(self.request.0, self.buffer.cast(), CHUNK as u32, std::ptr::null_mut()) }.map_err(context(host))?;
        self.complete_read(transfer, started)
    }

    fn complete_read(&mut self, transfer: &mut Download<'_>, started: Instant) -> Result<&[u8], PlatformError> {
        let read = self.wait(WINHTTP_CALLBACK_STATUS_READ_COMPLETE, transfer, started)? as usize;
        if read > CHUNK { return Err(PlatformError::new(-1, "invalid response length")); }
        self.readable = read != 0;
        Ok(unsafe { std::slice::from_raw_parts(self.buffer, read) })
    }

    fn wait(&self, expected: u32, transfer: &mut Download<'_>, started: Instant) -> Result<u32, PlatformError> {
        let (event, value) = transfer.wait(&self.events, || check_deadline(started.elapsed()))?;
        if event == WINHTTP_CALLBACK_STATUS_REQUEST_ERROR {
            return Err(PlatformError::new(i64::from(value), format!("HTTP request failed ({value})")));
        }
        if event != expected { return Err(PlatformError::new(-1, "unexpected download event")); }
        Ok(value)
    }
}

pub(crate) fn download(url: &str, out: &mut dyn Write, progress: &mut dyn FnMut(u64, Option<u64>) -> bool) -> Result<(), PlatformError> {
    let started = std::time::Instant::now();
    let endpoint = aster_platform::http::validate("GET", url, &[], &[]).map_err(|_| PlatformError::new(-1, "invalid https address"))?;
    let host = endpoint.host;
    let agent = HSTRING::from(format!("Aster/{}", env!("CARGO_PKG_VERSION")));
    let session = Handle::new(unsafe { WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), WINHTTP_FLAG_ASYNC) }, "WinHttpOpen")?;
    unsafe { WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS) }.map_err(context("WinHttpSetTimeouts"))?;
    let connection = Handle::new(unsafe { WinHttpConnect(session.0, &HSTRING::from(host), endpoint.port, 0) }, host)?;
    let request = Handle::new(unsafe { WinHttpOpenRequest(connection.0, &HSTRING::from("GET"), &HSTRING::from(endpoint.resource.as_str()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE) }, url)?;
    let mut download = Download::begin(out, progress, None)?;
    let mut request = AsyncRequest::new(request, Vec::new())?.send_headers(host, None, &mut download, started)?;
    aster_platform::http::check_response(status_code(query_number(&request.request, WINHTTP_QUERY_STATUS_CODE)))?;
    let total = query_number(&request.request, WINHTTP_QUERY_CONTENT_LENGTH);
    download.checkpoint(total)?;
    loop {
        let chunk = request.read_chunk(host, &mut download, started)?;
        if chunk.is_empty() { return download.finish(total); }
        download.chunk(chunk, total)?;
    }
}

pub(crate) fn http_request(method: &str, url: &str, headers: &[(String, String)], body: &[u8], active: &dyn Fn() -> bool) -> Result<aster_platform::http::Response, PlatformError> {
    use aster_platform::http::{validate, MAX_RESPONSE};
    let ep = validate(method, url, headers, body)?;
    let agent = HSTRING::from(format!("Aster/{}", env!("CARGO_PKG_VERSION")));
    let session = Handle::new(unsafe { WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), WINHTTP_FLAG_ASYNC) }, "WinHttpOpen")?;
    unsafe { WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS) }.map_err(context("WinHttpSetTimeouts"))?;
    let conn = Handle::new(unsafe { WinHttpConnect(session.0, &HSTRING::from(ep.host), ep.port, 0) }, ep.host)?;
    let req = Handle::new(unsafe { WinHttpOpenRequest(conn.0, &HSTRING::from(method), &HSTRING::from(ep.resource), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE) }, ep.host)?;
    let disable = WINHTTP_DISABLE_REDIRECTS;
    unsafe { WinHttpSetOption(Some(req.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&disable.to_ne_bytes())) }.map_err(context(ep.host))?;
    let mut fields = String::new();
    for (name, value) in headers { fields.push_str(&format!("{name}: {value}\r\n")); }
    let fields = fields.encode_utf16().collect::<Vec<_>>();
    let started = std::time::Instant::now();
    let mut sink = std::io::sink();
    let mut progress = |_, _| active();
    let mut control = Download::begin(&mut sink, &mut progress, None)?;
    let mut request = AsyncRequest::new(req, body.to_owned())?.send_headers(ep.host, Some(&fields), &mut control, started)?;
    let status = status_code(query_number(&request.request, WINHTTP_QUERY_STATUS_CODE)).ok_or_else(|| PlatformError::new(-1, "Missing HTTP status"))?;
    let mut raw = vec![0u16; 32768];
    let mut size = (raw.len() * 2) as u32;
    unsafe { WinHttpQueryHeaders(request.request.0, WINHTTP_QUERY_RAW_HEADERS_CRLF, PCWSTR::null(), Some(raw.as_mut_ptr().cast()), &mut size, std::ptr::null_mut()) }.map_err(context(ep.host))?;
    let raw = String::from_utf16_lossy(&raw[..size as usize / 2]);
    let received = raw.lines().skip(1).filter_map(|line| line.split_once(':')).map(|(k,v)| (k.trim().into(), v.trim().into())).collect();
    let mut data = Vec::new();
    loop {
        control.checkpoint(None)?;
        let chunk = request.read_chunk(ep.host, &mut control, started)?;
        if chunk.is_empty() { break; }
        if data.len() + chunk.len() > MAX_RESPONSE { return Err(PlatformError::new(-1, "HTTPS response too large")); }
        data.extend_from_slice(chunk);
    }
    Ok((status, received, data))
}

fn created(process: windows::Win32::Foundation::HANDLE) -> Option<u64> {
    let (mut creation, mut exit, mut kernel, mut user) = Default::default();
    unsafe { windows::Win32::System::Threading::GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) }.ok()?;
    Some(u64::from(creation.dwHighDateTime) << 32 | u64::from(creation.dwLowDateTime))
}

pub(crate) fn wait_exit(pid: u32, limit: Duration) {
    use windows::Win32::System::Threading::{GetCurrentProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let Ok(process) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return };
    let process = unsafe { windows_core::Owned::new(process) };
    if created(*process).zip(created(unsafe { GetCurrentProcess() })).is_some_and(|(theirs, ours)| theirs > ours) { return; }
    unsafe { WaitForSingleObject(*process, limit.as_millis().min(u32::MAX as u128) as u32); }
}

pub(crate) fn command_line(args: &[String]) -> String {
    crate::arguments::join(args.iter().map(String::as_str), crate::arguments::QuoteMode::Always)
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
