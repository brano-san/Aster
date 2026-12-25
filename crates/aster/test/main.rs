use super::*;

#[test]
fn placement_round_trips_and_rejects_garbage() {
    let p = Placement { x: -8, y: 20, width: 1200, height: 700, maximized: true };
    assert_eq!(parse_placement(&format_placement(&p)), Some(p));
    assert_eq!(parse_placement("1 2 3"), None);
    assert_eq!(parse_placement(""), None);
}

#[test]
fn hidden_start_requires_both_the_request_and_a_configured_activation_mode() {
    let mut config = Config::default();
    assert!(!starts_hidden(&config, &cli::Command::Hidden));
    config.appearance.tray = true;
    assert!(starts_hidden(&config, &cli::Command::Hidden));
    assert!(!starts_hidden(&config, &cli::Command::Window));
    config.appearance.tray = false;
    config.appearance.dock = aster_core::config::Dock::Top;
    assert!(starts_hidden(&config, &cli::Command::Hidden));
}

#[test]
fn portable_mode_requires_a_data_directory_beside_the_executable() {
    let root = std::env::temp_dir().join(format!("aster-portable-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let exe = root.join("aster");
    let data = root.join("data");
    let fallback = || Some(root.join("system"));
    assert_eq!(choose_config_dir(Some(&exe), fallback), fallback());
    std::fs::write(&data, []).unwrap();
    assert_eq!(choose_config_dir(Some(&exe), fallback), fallback());
    std::fs::remove_file(&data).unwrap();
    std::fs::create_dir(&data).unwrap();
    assert_eq!(choose_config_dir(Some(&exe), || None), Some(data.clone()));
    assert_eq!(choose_config_dir(None, fallback), fallback());
    std::fs::remove_dir(data).unwrap();
    std::fs::remove_dir(root).unwrap();
}

pub(super) fn say(_: &str) {
    panic!("Unexpected console output from the GUI")
}

#[test]
fn launch_queries_require_a_reply_and_print_requested_ids() {
    let request = cli::Request { cwd: Some("work".into()), command: cli::Command::Profile { name: "Build".into() } };
    assert!(forward_request(&request, false, |_| Ok(String::new()), say).unwrap());
    assert!(!forward_request(&request, true, |_| Err(std::io::ErrorKind::NotFound.into()), say).unwrap());
    assert!(!forward_request(&request, true, |_| Err(std::io::ErrorKind::PermissionDenied.into()), say).unwrap());
    assert!(forward_request(&request, true, |_| Err(std::io::ErrorKind::BrokenPipe.into()), say).is_err());
    let mut printed = String::new();
    assert!(forward_request(&request, true, |text| {
        assert!(matches!(serde_json::from_str(text), Ok(cli::Query::Forward { print_id: true, .. })));
        Ok("2:17".into())
    }, |id| printed.push_str(id)).unwrap());
    assert_eq!(printed, "2:17");
}

#[test]
fn geometry_is_optional_and_locked_settings_defer_the_decision() {
    let saved = Some(Placement { x: 5, y: 7, width: 900, height: 600, maximized: true });
    assert_eq!(startup_placement(saved, true, false), (saved, None));
    assert_eq!(startup_placement(saved, false, false), (None, None));
    assert_eq!(startup_placement(saved, true, true), (None, saved));
    assert_eq!(startup_placement(Some(Placement::default()), true, false), (None, None));
}

#[test]
fn cli_output_tolerates_closed_pipes_and_preserves_line_endings() {
    struct Closed;
    impl std::io::Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> { Err(std::io::ErrorKind::BrokenPipe.into()) }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    write_cli(Closed, "version");
    let mut output = Vec::new();
    write_cli(&mut output, "version");
    write_cli(&mut output, "[]\n");
    assert_eq!(output, b"version\n[]\n");
}

#[test]
fn instance_accepts_then_dies_without_answering() {
    use aster_platform::instance;
    use std::{net::{TcpListener, TcpStream}, sync::{Arc, mpsc}};
    let address = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(address.local_addr().unwrap()).unwrap();
    let (server, _) = address.accept().unwrap();
    let (commands, incoming) = instance::launch_channel();
    let (queries, pending) = mpsc::channel();
    instance::Server::default().serve(server, commands, Some(instance::QuerySink { sender: queries, is_launch: cli::pending_launch }), Arc::new(|| {}), |_, _| Ok(()));
    let request = cli::Request { cwd: None, command: cli::Command::Window };
    let forwarded = forward_request(&request, false, move |message| {
        instance::write_request(&mut client, message)?;
        drop(pending.recv().unwrap());
        drop(incoming);
        instance::read_reply(&mut client)
    }, say);
    assert!(forwarded.is_err());
}

#[test]
fn an_instance_that_is_closing_lets_the_launch_start_its_own_window() {
    use aster_platform::instance;
    use std::{net::{TcpListener, TcpStream}, sync::{Arc, mpsc}};
    let address = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(address.local_addr().unwrap()).unwrap();
    let (server, _) = address.accept().unwrap();
    let (commands, _incoming) = instance::launch_channel();
    let (queries, pending) = mpsc::channel();
    drop(pending);
    instance::Server::default().serve(server, commands, Some(instance::QuerySink { sender: queries, is_launch: cli::pending_launch }), Arc::new(|| {}), |_, _| Ok(()));
    let request = cli::Request { cwd: None, command: cli::Command::Window };
    let forwarded = forward_request(&request, false, move |message| {
        instance::write_request(&mut client, message)?;
        instance::read_reply(&mut client)
    }, say);
    assert!(!forwarded.unwrap());
}

#[test]
fn safe_mode_only_consumes_a_leading_application_option() {
    for values in [vec!["run", "--", "task", "--safe-mode"], vec!["paste", "--safe-mode"]] {
        let mut args: Vec<_> = values.iter().map(|s| s.to_string()).collect();
        assert!(!take_safe_mode(&mut args));
        assert_eq!(args, values);
        args.insert(0, "--safe-mode".into());
        assert!(take_safe_mode(&mut args));
        assert_eq!(args, values);
    }
}

#[test]
fn redirected_json_survives_short_writes() {
    struct Pipe(Vec<u8>);
    impl std::io::Write for Pipe {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            let count = data.len().min(2);
            self.0.extend_from_slice(&data[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let mut pipe = Pipe(Vec::new());
    let json = r#"[{"title":"界"}]"#;
    write_cli(&mut pipe, json);
    assert_eq!(pipe.0, format!("{json}\n").as_bytes());
}

#[test]
fn unknown_forwarded_profile_reports_once_with_and_without_id() {
    let request = cli::Request { cwd: None, command: cli::Command::Profile { name: "missing".into() } };
    for print_id in [false, true] {
        let rejected = forward_request(&request, print_id, |_| {
            let error = b"unknown profile or invalid launch";
            let mut packet = vec![1];
            packet.extend_from_slice(&(error.len() as u64).to_le_bytes());
            packet.extend_from_slice(error);
            aster_platform::instance::read_reply(&mut &packet[..])
        }, say).unwrap_err();
        assert_eq!(rejected.to_string(), "unknown profile or invalid launch");
    }
}

#[test]
fn only_live_forwarded_launch_queries_may_use_the_reserve() {
    let request = cli::Request { cwd: None, command: cli::Command::Window };
    let launch = |deadline| serde_json::to_string(&cli::Query::Forward { request: request.clone(), print_id: false, deadline }).unwrap();
    assert!(cli::pending_launch(&launch(u64::MAX)));
    assert!(!cli::pending_launch(&launch(0)));
    assert!(!cli::pending_launch(&serde_json::to_string(&cli::Query::PaneList).unwrap()));
}

#[test]
fn lost_reply_after_accepted_run_does_not_repeat_launch() {
    for command in [cli::Command::Window, cli::Command::Run { command: vec!["task".into()], pause: false, dir: None }, cli::Command::Profile { name: "Build".into() }] {
        let request = cli::Request { cwd: None, command };
        for error in [std::io::ErrorKind::UnexpectedEof, std::io::ErrorKind::TimedOut, std::io::ErrorKind::BrokenPipe] {
            let (accepted, launches) = std::sync::mpsc::channel();
            let result = forward_request(&request, false, move |message| {
                assert!(cli::pending_launch(message));
                accepted.send(()).unwrap();
                Err(error.into())
            }, |_| panic!());
            assert_eq!(launches.try_iter().count() + usize::from(matches!(result, Ok(false))), 1);
            assert!(result.is_err());
        }
        assert!(!forward_request(&request, false, |_| Err(std::io::ErrorKind::ConnectionRefused.into()), say).unwrap());
    }
}

fn closing_reply() -> std::io::Result<String> {
    aster_platform::instance::read_reply(&mut &[2, 0, 0, 0, 0, 0, 0, 0, 0][..])
}

#[test]
fn a_launch_waits_for_the_closing_instance_and_takes_its_endpoint() {
    let request = cli::Request { cwd: None, command: cli::Command::Window };
    for last in [std::io::ErrorKind::NotFound, std::io::ErrorKind::BrokenPipe, std::io::ErrorKind::UnexpectedEof] {
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = asked.clone();
        let pauses = std::cell::Cell::new(0);
        let claimed = claim_instance(&request, false, || (pauses.get() == 4).then_some("endpoint"), move |_| {
            if count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 3 { closing_reply() } else { Err(last.into()) }
        }, say, |_| pauses.set(pauses.get() + 1));
        assert_eq!(claimed.unwrap(), Some(Some("endpoint")));
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 5);
    }
}

#[test]
fn a_launch_waiting_for_the_endpoint_is_handed_to_the_new_owner() {
    let request = cli::Request { cwd: None, command: cli::Command::Window };
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let claimed = claim_instance(&request, false, || None::<()>, move |_| {
        if asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 { closing_reply() } else { Ok(String::new()) }
    }, say, |_| {});
    assert_eq!(claimed.unwrap(), None);
}

#[test]
fn waiting_for_the_endpoint_is_bounded_and_only_follows_a_closing_reply() {
    let request = cli::Request { cwd: None, command: cli::Command::Window };
    let pauses = std::cell::Cell::new(0);
    let pause = |_| pauses.set(pauses.get() + 1);
    for kind in [std::io::ErrorKind::NotFound, std::io::ErrorKind::PermissionDenied, std::io::ErrorKind::ConnectionRefused] {
        assert_eq!(claim_instance(&request, false, || None::<()>, move |_| Err(kind.into()), say, pause).unwrap(), Some(None));
    }
    assert_eq!(pauses.get(), 0);
    assert_eq!(claim_instance(&request, false, || None::<()>, |_| closing_reply(), say, pause).unwrap(), Some(None));
    assert_eq!(pauses.get(), 300);
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    assert!(claim_instance(&request, false, || None::<()>, move |_| {
        if asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 { closing_reply() } else { Err(std::io::ErrorKind::TimedOut.into()) }
    }, say, pause).is_err());
}

#[test]
fn a_config_that_cannot_be_parsed_at_startup_keeps_its_error_and_its_file() {
    let dir = crate::test_dir::TestDir::new("startup-config");
    let path = dir.join("config.toml");
    let created = load_config(&path);
    assert!(created.created && created.error.is_none());
    let broken = "version = 2\n[terminal]\nfont-size = \n";
    std::fs::write(&path, broken).unwrap();
    let loaded = load_config(&path);
    assert!(loaded.error.is_some_and(|error| error.contains("Line 3")));
    assert!(!loaded.created && !loaded.encrypted);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
}
