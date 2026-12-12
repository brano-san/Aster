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
    read_lengths(&b"HTTP/1.1 302 Found\nContent-Length: 30\n\nHTTP/2 200\n\n"[..], &length);
    assert_eq!(length.load(Ordering::Acquire), 0);
    read_lengths(&b"HTTP/2 200\nContent-Length: 50\n"[..], &length);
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
