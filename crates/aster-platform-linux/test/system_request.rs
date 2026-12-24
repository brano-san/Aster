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

#[test]
fn a_program_that_does_not_end_is_stopped_with_its_children_and_collected() {
    let path = std::env::temp_dir().join(format!("aster-stalled-{}", std::process::id()));
    let started = Instant::now();
    let error = run(Command::new("sh").args(["-c", "sleep 60 & echo $$ $! > \"$0\"; wait"]).arg(&path), true, Duration::from_secs(2)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(30));
    let pids: Vec<libc::pid_t> = std::fs::read_to_string(&path).unwrap().split_whitespace().map(|pid| pid.parse().unwrap()).collect();
    std::fs::remove_file(path).unwrap();
    let [shell, sleeper] = pids[..] else { panic!("{pids:?}") };
    assert_eq!(unsafe { libc::waitpid(shell, std::ptr::null_mut(), libc::WNOHANG) }, -1);
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ECHILD));
    let running = || std::fs::read_to_string(format!("/proc/{sleeper}/stat")).is_ok_and(|stat| !stat.contains(") Z "));
    let deadline = Instant::now() + Duration::from_secs(10);
    while running() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(10)); }
    assert!(!running());
}
