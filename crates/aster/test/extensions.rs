use super::*;

#[test]
fn missing_command_and_stopped_host_report_to_the_originating_window() {
    #[cfg(windows)]
    use aster_platform_windows::Windows as Native;
    #[cfg(target_os = "linux")]
    use aster_platform_linux::Linux as Native;
    let (tx, rx) = unbounded();
    let (host, worker) = Host::start::<Native>(None, move |event| tx.send(event).unwrap()).unwrap();
    let request = || Request::Run { extension: "missing".into(), command: "run".into(), title: String::new(), cwd: None, cwd_pid: None };
    host.send(2, request());
    assert!(matches!(rx.recv_timeout(std::time::Duration::from_secs(5)), Ok(Event::CommandFailed(2, CommandError::Missing))));
    drop(host);
    drop(worker);
    let (input, pending) = unbounded();
    drop(pending);
    let (post, events) = unbounded();
    Host(input, Arc::new(move |event| post.send(event).unwrap())).send(3, request());
    assert!(matches!(events.try_recv(), Ok(Event::CommandFailed(3, CommandError::Stopped))));
}
