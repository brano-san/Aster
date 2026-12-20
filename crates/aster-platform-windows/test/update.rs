use super::*;

fn split(line: &str) -> Vec<String> {
    use windows::Win32::UI::Shell::CommandLineToArgvW;
    let wide: Vec<u16> = format!("aster.exe {line}").encode_utf16().chain([0]).collect();
    let mut n = 0;
    let argv = unsafe { CommandLineToArgvW(PCWSTR(wide.as_ptr()), &mut n) };
    assert!(!argv.is_null() && n > 0);
    let args = unsafe { std::slice::from_raw_parts(argv, n as usize) }.iter().skip(1).map(|a| unsafe { a.to_string() }.unwrap()).collect();
    unsafe {
        let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(argv.cast())));
    }
    args
}

#[test]
fn arguments_for_the_elevated_copy_arrive_exactly_as_given() {
    let args: Vec<String> = [r"--install-update", r"C:\Users\Ann Lee\AppData\Local\Temp\aster-update-7.zip", "c2lnbmF0dXJl+/==", r"C:\dir\", r#"say "hi""#, ""].map(str::to_owned).to_vec();
    assert_eq!(split(&command_line(&args)), args);
}

#[test]
fn no_arguments_make_an_empty_command_line() {
    assert_eq!(command_line(&[]), "");
}

#[test]
fn plain_http_is_refused_before_any_connection() {
    let mut out = Vec::new();
    let e = download("http://example.com/a.zip", &mut out, &mut |_, _| true).unwrap_err();
    assert!(e.message.contains("https"), "{}", e.message);
    assert!(out.is_empty());
}

#[test]
fn waiting_for_a_process_that_is_gone_returns_at_once() {
    let start = std::time::Instant::now();
    wait_exit(u32::MAX - 3, Duration::from_secs(5));
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn downloads_limit_actual_bytes_and_duration_without_a_length_header() {
    use aster_platform::http::Download;
    let mut output = Vec::new();
    let mut accept = |_, _| true;
    assert!(Download::begin(&mut output, &mut accept, Some(256 << 20)).is_ok());
    assert!(Download::begin(&mut output, &mut accept, Some((256 << 20) + 1)).is_err());
    assert!(Download::begin(&mut output, &mut accept, Some(u64::MAX)).is_err());
    assert!(Download::begin(&mut output, &mut accept, Some(3)).unwrap().chunk(b"1234", None).is_err());
    assert!(check_deadline(Duration::from_secs(601)).is_err());
    let mut bytes = Vec::new();
    assert!(download("https://example.com/\0", &mut bytes, &mut |_, _| true).is_err());
}

#[test]
fn elevated_launch_requires_a_process_handle() {
    assert!(wait_for_exit(Default::default()).is_err());
}

#[test]
fn both_quote_modes_preserve_empty_unicode_and_backslash_runs() {
    let mut args = vec![String::new(), "текст".into(), "🙂".into(), "plain".into()];
    for n in 0..=16 {
        let run = "\\".repeat(n);
        args.extend([format!("prefix {run}"), format!("{run}\"tail"), format!("left{run}right")]);
    }
    assert_eq!(split(&command_line(&args)), args);
    let joined = crate::conpty::command_line("aster", &args);
    assert_eq!(split(joined.strip_prefix("aster ").unwrap()), args);
    assert_eq!(command_line(&["plain".to_owned(), "two words".to_owned()]), r#""plain" "two words""#);
}

#[test]
fn launch_with_one_hundred_quoted_arguments_fits_initial_capacity() {
    let args: Vec<_> = (0..100).map(|i| format!("test argument {i}")).collect();
    let joined = crate::conpty::command_line("aster", &args);
    assert_eq!(joined.capacity(), joined.len() + 3);
    assert_eq!(joined, format!("aster {}", command_line(&args)));
}

#[test]
fn short_async_error_does_not_read_past_callback_data() {
    let (events, rx) = std::sync::mpsc::channel();
    let callback = Box::new(Callback { events, _storage: Vec::new(), _payload: Vec::new() });
    let context = Box::into_raw(callback) as usize;
    let mut result = WINHTTP_ASYNC_RESULT::default();
    unsafe {
        download_status(std::ptr::null_mut(), context, WINHTTP_CALLBACK_STATUS_REQUEST_ERROR, std::ptr::from_mut(&mut result).cast(), 1);
        download_status(std::ptr::null_mut(), context, WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING, std::ptr::null_mut(), 0);
    }
    assert_eq!(rx.try_recv().unwrap().1, windows::Win32::Foundation::ERROR_INVALID_DATA.0);
}

#[test]
fn closing_idle_download_releases_callback_storage() {
    let session = Handle::new(unsafe { WinHttpOpen(w!("Aster"), WINHTTP_ACCESS_TYPE_NO_PROXY, PCWSTR::null(), PCWSTR::null(), WINHTTP_FLAG_ASYNC) }, "session").unwrap();
    let connection = Handle::new(unsafe { WinHttpConnect(session.0, w!("localhost"), 443, 0) }, "connection").unwrap();
    let request = Handle::new(unsafe { WinHttpOpenRequest(connection.0, w!("GET"), w!("/"), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE) }, "request").unwrap();
    let mut pending = AsyncRequest::new(request, Vec::new()).unwrap();
    let mut sink = std::io::sink();
    let mut progress = |_, _| true;
    let mut control = Download::begin(&mut sink, &mut progress, None).unwrap();
    unsafe { download_status(std::ptr::null_mut(), pending.context, WINHTTP_CALLBACK_STATUS_READ_COMPLETE, std::ptr::null_mut(), 1); }
    assert_eq!(pending.complete_read(&mut control, Instant::now()).unwrap(), [0]);
    assert!(std::mem::take(&mut pending.readable));
    assert!(pending.complete_read(&mut control, Instant::now() - Duration::from_secs(601)).is_err());
    unsafe { download_status(std::ptr::null_mut(), pending.context, WINHTTP_CALLBACK_STATUS_READ_COMPLETE, std::ptr::null_mut(), 2); }
    assert!(pending.read_chunk("localhost", &mut control, Instant::now()).is_err());
    assert_eq!(pending.events.try_recv().unwrap(), (WINHTTP_CALLBACK_STATUS_READ_COMPLETE, 2));
    drop(pending.request);
    assert_eq!(pending.events.recv_timeout(Duration::from_secs(5)), Err(std::sync::mpsc::RecvTimeoutError::Disconnected));
}

#[test]
fn oversized_http_status_never_wraps_to_success() {
    assert_eq!(status_code(Some(200)), Some(200));
    assert_eq!(status_code(Some(65536 + 200)), None);
    assert_eq!(status_code(None), None);
}

#[test]
fn a_process_created_after_us_is_not_the_one_we_wait_for() {
    let mut later = std::process::Command::new("cmd").args(["/c", "ping -n 30 127.0.0.1 >nul"]).spawn().unwrap();
    let start = std::time::Instant::now();
    wait_exit(later.id(), Duration::from_secs(5));
    let skipped = start.elapsed();
    let _ = later.kill();
    let _ = later.wait();
    assert!(skipped < Duration::from_secs(2), "{skipped:?}");
    let start = std::time::Instant::now();
    wait_exit(std::process::id(), Duration::from_millis(300));
    assert!(start.elapsed() >= Duration::from_millis(250));
}
