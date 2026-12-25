use super::*;

#[test]
fn plain_http_is_refused_before_curl_starts() {
    let mut out = Vec::new();
    let e = download("http://example.com/a.tar.gz", &mut out, &mut |_, _| true).unwrap_err();
    assert!(e.message.contains("https"), "{}", e.message);
    assert!(out.is_empty());
}

#[test]
fn a_finished_process_is_not_waited_for() {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    let start = Instant::now();
    wait_exit(pid, Duration::from_secs(5));
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(alive(std::process::id()));
}

#[test]
fn download_errors_omit_the_url() {
    let error = download("http://example.test/?token=private", &mut Vec::new(), &mut |_, _| true).unwrap_err();
    assert!(!error.message.contains("private"));
}

#[test]
fn redirect_lengths_do_not_describe_the_final_body() {
    let length = AtomicU64::new(0);
    read_lengths(&b"HTTP/1.1 302 Found\nContent-Length: 30\n\nHTTP/2 200\n\n"[..], &length).unwrap();
    assert_eq!(length.load(Ordering::Acquire), 0);
    read_lengths(&b"HTTP/2 200\nContent-Length: 50\n"[..], &length).unwrap();
    assert_eq!(length.load(Ordering::Acquire), 50);
    assert!(curl().get_args().any(|arg| arg == "--globoff"));
}

#[test]
fn full_headers_leave_room_for_the_entire_response_and_limit_probe() {
    use aster_platform::http::MAX_RESPONSE;
    let mut head = b"HTTP/1.1 200 OK\r\nX: ".to_vec();
    head.resize(65536, b'a');
    head.extend_from_slice(b"\r\n\r\n");
    let response = |size| head.as_slice().chain(std::io::repeat(1).take(size as u64));
    assert_eq!(read_response(response(MAX_RESPONSE)).unwrap().2.len(), MAX_RESPONSE);
    assert!(read_response(response(MAX_RESPONSE + 1)).is_err());
}

#[test]
fn manifest_redirect_then_404_means_no_release() {
    for code in [404, 503] {
        let headers = format!("HTTP/1.1 302 Found\r\nContent-Length: 42\r\n\r\nHTTP/2 {code}\r\nContent-Length: 4\r\n\r\n");
        let (status, total) = read_lengths(headers.as_bytes(), &AtomicU64::new(0)).unwrap();
        assert_eq!(total, None);
        assert_eq!(check_response(status).unwrap_err().code, code);
    }
    let (status, total) = read_lengths(&b"HTTP/2 200\nContent-Length: 0\n"[..], &AtomicU64::new(0)).unwrap();
    assert!(check_response(status).is_ok());
    assert_eq!(total, Some(0));
}

#[test]
fn binary_redirect_headers_do_not_hide_final_status() {
    for code in [404, 503, 200] {
        let mut bytes = b"HTTP/1.1 302 Found\r\nX-Trace: \xff\r\n\r\n".to_vec();
        bytes.extend(format!("HTTP/2 {code}\r\nX-Trace: ").bytes());
        bytes.extend(b"\xff\r\nContent-Length: 12\r\n\r\n");
        let (status, total) = read_lengths(bytes.as_slice(), &AtomicU64::default()).unwrap();
        assert_eq!(status, Some(code));
        assert_eq!(total, (code == 200).then_some(12));
    }
}

#[test]
fn header_read_failure_is_not_an_empty_response() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> { Err(ErrorKind::BrokenPipe.into()) }
    }
    assert_eq!(read_lengths(Broken, &AtomicU64::default()).unwrap_err().kind(), ErrorKind::BrokenPipe);
}

#[test]
fn a_process_started_after_us_is_not_the_one_we_wait_for() {
    std::thread::sleep(Duration::from_millis(30));
    let mut later = std::process::Command::new("sleep").arg("30").spawn().unwrap();
    let start = Instant::now();
    wait_exit(later.id(), Duration::from_secs(5));
    let skipped = start.elapsed();
    let _ = later.kill();
    let _ = later.wait();
    assert!(skipped < Duration::from_secs(2), "{skipped:?}");
    let start = Instant::now();
    wait_exit(std::process::id(), Duration::from_millis(300));
    assert!(start.elapsed() >= Duration::from_millis(250));
}
