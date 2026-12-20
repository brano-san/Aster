use aster_platform::http::check_response;
use aster_platform::PlatformError;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CHUNK: usize = 64 * 1024;

fn failed(e: impl std::fmt::Display) -> PlatformError {
    PlatformError::new(-1, e.to_string())
}

fn curl() -> std::process::Command {
    let mut cmd = crate::child_env::command("curl");
    cmd.args(["--disable", "--globoff", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "30", "--max-time", "900", "-A", concat!("Aster/", env!("CARGO_PKG_VERSION"))]);
    cmd
}

fn start_curl(url: &str, headers: std::io::PipeWriter) -> Result<std::process::Child, PlatformError> {
    curl().args(["-fsSL", "--suppress-connect-headers", "-D", "/dev/stderr", "--", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(headers)
        .spawn()
        .map_err(|e| match e.kind() {
            ErrorKind::NotFound => failed("curl is not installed; install it to download updates"),
            _ => failed(format!("curl: {e}")),
        })
}

fn read_lengths(headers: impl Read, length: &AtomicU64) -> std::io::Result<(Option<u16>, Option<u64>)> {
    let mut status = None;
    let mut total = None;
    let mut headers = BufReader::new(headers);
    let mut line = Vec::new();
    loop {
        line.clear();
        if headers.read_until(b'\n', &mut line)? == 0 { break; }
        let line = line.trim_ascii();
        if line.starts_with(b"HTTP/") {
            let code = line.split(u8::is_ascii_whitespace).filter(|field| !field.is_empty()).nth(1);
            status = code.and_then(|code| std::str::from_utf8(code).ok()?.parse().ok());
            total = None;
            length.store(0, Ordering::Release);
        } else if matches!(status, Some(200..=299)) {
            let Some(colon) = line.iter().position(|&b| b == b':') else { continue };
            if line[..colon].eq_ignore_ascii_case(b"content-length") {
                total = std::str::from_utf8(line[colon + 1..].trim_ascii()).ok().and_then(|n| n.parse().ok());
                length.store(total.unwrap_or(0), Ordering::Release);
            }
        }
    }
    Ok((status, total))
}


pub(crate) fn download(url: &str, out: &mut dyn Write, progress: &mut dyn FnMut(u64, Option<u64>) -> bool) -> Result<(), PlatformError> {
    if !url.starts_with("https://") {
        return Err(failed("only https addresses are downloaded"));
    }
    let mut download = aster_platform::http::Download::begin(out, progress, None)?;
    use std::os::fd::AsFd;
    let length = Arc::new(AtomicU64::new(0));
    let seen = length.clone();
    let (headers, writer) = std::io::pipe().map_err(failed)?;
    let (tx, rx) = std::sync::mpsc::channel();
    let _reader = crate::child_pipe::open(headers).map_err(failed)?.spawn(move |headers| {
        let _ = tx.send(read_lengths(headers, &seen));
    }).map_err(failed)?;
    let mut child = start_curl(url, writer)?;
    let started = Instant::now();
    let deadline = || if started.elapsed() > Duration::from_secs(900) { Err(failed("download timed out")) } else { Ok(()) };
    let outcome = (|| {
        let mut body = child.stdout.take().ok_or_else(|| failed("no download output"))?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            deadline()?;
            match crate::poll::poll([(body.as_fd(), libc::POLLIN)], 100) {
                Ok([0]) => { download.checkpoint(None)?; continue; }
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(failed(error)),
                Ok(_) => {}
            }
            let n = match body.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(failed(e)),
            };
            let total = Some(length.load(Ordering::Acquire)).filter(|&t| t > 0);
            download.chunk(&buf[..n], total)?;
        }
        let response = download.wait(&rx, deadline)?.map_err(failed)?;
        loop {
            if let Some(status) = child.try_wait().map_err(failed)? { return Ok((status, response)); }
            deadline()?;
            download.checkpoint(None)?;
            std::thread::sleep(Duration::from_millis(25));
        }
    })();
    let (status, (code, total)) = outcome.inspect_err(|_| {
        let _ = child.kill();
        let _ = child.wait();
    })?;
    check_response(code)?;
    if !status.success() {
        return Err(PlatformError::new(status.code().unwrap_or(-1).into(), format!("download failed ({status})")));
    }
    download.finish(total)
}

pub(crate) fn http_request(method: &str, url: &str, headers: &[(String, String)], body: &[u8], active: &dyn Fn() -> bool) -> Result<aster_platform::http::Response, PlatformError> {
    use std::os::{fd::{AsRawFd, FromRawFd}, unix::process::CommandExt};
    use std::io::{Seek, SeekFrom};
    use aster_platform::http::validate;
    validate(method, url, headers, body)?;
    let mut cmd = curl();
    cmd.args(["-sS", "--suppress-connect-headers", "--include", "--header", "Expect:", "--header", "@-", "--request", method]);
    let mut payload = None;
    if method == "PUT" {
        let fd = unsafe { libc::memfd_create(c"aster-sync".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 { return Err(failed(std::io::Error::last_os_error())); }
        let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
        f.write_all(body).and_then(|_| f.seek(SeekFrom::Start(0))).map_err(failed)?;
        let fd = f.as_raw_fd();
        cmd.arg("--data-binary").arg(format!("@/proc/self/fd/{fd}"));
        unsafe { cmd.pre_exec(move || if libc::fcntl(fd, libc::F_SETFD, 0) == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) }); }
        payload = Some(f);
    }
    let mut input = Vec::new();
    for (k,v) in headers { writeln!(input, "{k}: {v}").map_err(failed)?; }
    if !active() { return Err(failed("cancelled")); }
    let mut child = cmd.args(["--", url]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(failed)?;
    drop(payload);
    let response = crate::system_request::finish_while(&mut child, Some(&input), Duration::from_secs(300),
        aster_platform::http::MAX_RESPONSE + 65540, active).map_err(failed)?;
    read_response(response.as_slice())
}

fn read_response(reader: impl Read) -> Result<aster_platform::http::Response, PlatformError> {
    use aster_platform::http::MAX_RESPONSE;
    let mut bytes = Vec::new();
    reader.take((MAX_RESPONSE + 65536 + 4 + 1) as u64).read_to_end(&mut bytes).map_err(failed)?;
    let end = bytes.windows(4).position(|w| w == b"\r\n\r\n").filter(|n| *n <= 65536).ok_or_else(|| failed("Invalid HTTP headers"))?;
    if bytes.len() - end - 4 > MAX_RESPONSE { return Err(failed("HTTPS response too large")); }
    let head = String::from_utf8_lossy(&bytes[..end]);
    let mut lines = head.lines();
    let code = lines.next().and_then(|s| s.split_whitespace().nth(1)).and_then(|n| n.parse().ok()).ok_or_else(|| failed("Invalid HTTP status"))?;
    let fields = lines.filter_map(|l| l.split_once(':')).map(|(k,v)| (k.trim().into(), v.trim().into())).collect();
    Ok((code, fields, bytes.split_off(end + 4)))
}

fn stat_fields(pid: u32) -> Option<Vec<Vec<u8>>> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let close = stat.iter().rposition(|&byte| byte == b')')?;
    Some(stat[close + 1..].split(|byte| byte.is_ascii_whitespace()).filter(|field| !field.is_empty()).map(<[u8]>::to_vec).collect())
}

fn alive(pid: u32) -> bool {
    stat_fields(pid).is_some_and(|fields| fields.first().is_some_and(|state| state.as_slice() != b"Z"))
}

fn start_time(pid: u32) -> Option<u64> {
    std::str::from_utf8(stat_fields(pid)?.get(19)?).ok()?.parse().ok()
}

pub(crate) fn wait_exit(pid: u32, limit: Duration) {
    if start_time(pid).zip(start_time(std::process::id())).is_some_and(|(theirs, ours)| theirs > ours) { return; }
    let end = Instant::now() + limit;
    while alive(pid) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
#[path = "../test/update.rs"]
mod tests;
