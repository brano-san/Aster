use super::*;

fn stalled(input: bool, output: bool) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "system_request::tests::wait_for_parent"])
        .env("ASTER_TEST_SYSTEM_WAIT", "1")
        .stdin(if input { Stdio::piped() } else { Stdio::null() })
        .stdout(if output { Stdio::piped() } else { Stdio::null() })
        .spawn().unwrap()
}

#[test]
fn wait_for_parent() {
    if std::env::var_os("ASTER_TEST_SYSTEM_WAIT").is_some() {
        loop { std::thread::park(); }
    }
}

#[test]
fn system_store_stall_releases_worker() {
    for input in [true, false] {
        let mut child = stalled(input, !input);
        let bytes = vec![0u8; 2 * MAX_OUTPUT];
        let result = finish(&mut child, input.then_some(&bytes), Duration::from_millis(100));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(child.try_wait().unwrap().is_some());
    }
}

#[test]
fn stalled_url_registration_does_not_block_launcher_shutdown() {
    let mut child = stalled(false, false);
    let error = finish(&mut child, None, Duration::from_millis(100)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(child.try_wait().unwrap().is_some());
    run(Command::new(std::env::current_exe().unwrap()).arg("--list"), false, Duration::from_secs(5)).unwrap();
}
