use super::*;
use std::path::PathBuf;

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn parsed(list: &[&str]) -> Parsed {
    parse(&args(list), Some(&PathBuf::from("/home/me")))
}

#[test]
fn no_arguments_open_a_window_and_flags_print_information() {
    assert_eq!(parsed(&[]), Parsed::Request(Command::Window));
    assert_eq!(parsed(&["--new-window"]), Parsed::Request(Command::Window));
    assert_eq!(parsed(&["--version"]), Parsed::Version);
    assert_eq!(parsed(&["doctor"]), Parsed::Doctor);
    assert_eq!(parsed(&["--doctor"]), Parsed::Doctor);
    assert!(matches!(parsed(&["doctor", "x"]), Parsed::Error(_)));
    assert_eq!(parsed(&["-h"]), Parsed::Help);
    assert!(matches!(parsed(&["--bogus"]), Parsed::Error(_)));
}

#[test]
fn folders_are_made_absolute_against_the_callers_folder() {
    let base = PathBuf::from("/home/me");
    assert_eq!(parsed(&["open"]), Parsed::Request(Command::Open { dir: base.join(".").to_string_lossy().into_owned() }));
    assert_eq!(parsed(&["src"]), Parsed::Request(Command::Open { dir: base.join("src").to_string_lossy().into_owned() }));
    let root = if cfg!(windows) { r"C:\work" } else { "/srv" };
    assert_eq!(parsed(&["open", root]), Parsed::Request(Command::Open { dir: root.into() }));
    assert!(matches!(parsed(&["open", "a", "b"]), Parsed::Error(_)));
    assert!(matches!(parsed(&["a", "b"]), Parsed::Error(_)));
}

#[test]
fn run_profile_and_paste_keep_their_words() {
    assert_eq!(parsed(&["run", "--", "make", "-j", "8"]), Parsed::Request(Command::Run { pause: false, command: args(&["make", "-j", "8"]), dir: None }));
    assert_eq!(parsed(&["run", "tool"]), Parsed::Request(Command::Run { pause: false, command: args(&["tool"]), dir: None }));
    assert!(matches!(parsed(&["run"]), Parsed::Error(_)));
    assert_eq!(parsed(&["profile", "Git", "Bash"]), Parsed::Request(Command::Profile { name: "Git Bash".into() }));
    assert_eq!(parsed(&["paste", "echo", "hi"]), Parsed::Request(Command::Paste { text: "echo hi".into() }));
}

#[test]
fn exec_forms_preserve_empty_and_option_like_arguments() {
    let command = args(&["tool", "two words", "", "--", "--dir", "literal", "a\"b"]);
    for flag in ["-e", "--"] {
        let mut invocation = vec![flag.to_owned()];
        invocation.extend(command.clone());
        let Parsed::Request(Command::Run { command: actual, .. }) = parse(&invocation, None) else { panic!("expected a run request") };
        assert_eq!(actual, command);
        assert!(matches!(parsed(&[flag]), Parsed::Error(_)));
    }
}

#[test]
fn exec_working_directory_is_resolved_before_forwarding() {
    let cli = ["--dir", "sub folder", "-e", "tool", "--dir", "literal"];
    let expected = PathBuf::from("/home/me").join("sub folder").to_string_lossy().into_owned();
    let Parsed::Request(command) = parsed(&cli) else { panic!("expected a run request") };
    let request = Request { cwd: Some("/home/me".into()), command };
    let request = Request::decode(&request.encode()).unwrap();
    let Command::Run { command, dir, .. } = request.command else { panic!("expected a run request") };
    assert_eq!(dir.as_deref(), Some(expected.as_str()));
    assert_eq!(command, args(&["tool", "--dir", "literal"]));
    assert_eq!(parsed(&["--working-directory=sub folder", "--", "tool"]), Parsed::Request(Command::Run { pause: false, command: args(&["tool"]), dir: Some(expected.clone()) }));
    assert_eq!(parsed(&["--working-directory", "sub folder", "-e", "tool"]), Parsed::Request(Command::Run { pause: false, command: args(&["tool"]), dir: Some(expected) }));
    assert!(matches!(parsed(&["--dir"]), Parsed::Error(_)));
    assert!(matches!(parsed(&["--dir=", "-e", "tool"]), Parsed::Error(_)));
    assert!(matches!(parsed(&["--working-directory", "src"]), Parsed::Error(_)));
}

#[test]
fn hidden_is_a_startup_request_and_an_exec_argument_after_the_delimiter() {
    assert_eq!(parsed(&["--hidden"]), Parsed::Request(Command::Hidden));
    assert!(matches!(parsed(&["--hidden", "open"]), Parsed::Error(_)));
    assert_eq!(parsed(&["-e", "tool", "--hidden"]), Parsed::Request(Command::Run { pause: false, command: args(&["tool", "--hidden"]), dir: None }));
}

#[test]
fn record_and_replay_fixtures_have_distinct_cli_routes() {
    assert_eq!(parsed(&["--record-vt-fixtures"]), Parsed::Request(Command::RecordVtFixture));
    assert_eq!(parsed(&["--replay-vt-fixture", "a fixture.json"]), Parsed::ReplayFixture("a fixture.json".into()));
    assert!(matches!(parsed(&["--replay-vt-fixture"]), Parsed::Error(_)));
    assert!(matches!(parsed(&["--replay-vt-fixture", "one.json", "two.json"]), Parsed::Error(_)));
}

#[test]
fn requests_survive_the_trip_between_instances() {
    let request = Request { cwd: Some("/tmp".into()), command: Command::Run { pause: false, command: args(&["ls", "-la"]), dir: None } };
    assert_eq!(Request::decode(r#"{"cwd":"/tmp","command":{"kind":"run","command":["ls","-la"]}}"#), Some(request.clone()));
    assert_eq!(Request::decode(&request.encode()), Some(request));
    assert_eq!(Request::decode("garbage"), None);
}

#[test]
#[cfg(windows)]
fn delegated_console_requests_carry_a_one_shot_token() {
    let token = "196e6dfa6258497b85681528382b6d17";
    let wire = format!(r#"{{"cwd":null,"command":{{"kind":"delegatedconsole","token":"{token}"}}}}"#);
    let request = Request::decode(&wire).expect("delegated console request");
    assert_eq!(request.encode(), wire);
    assert!(Request::decode(&wire.replace(token, "unexpected-pipe-name")).is_none());
}

#[test]
fn paste_path_takes_one_literal_path_and_forwards_it() {
    let path = r"C:\Work & Notes\plan.txt";
    let command = Command::PastePath { path: path.into() };
    assert_eq!(parsed(&["paste-path", path]), Parsed::Request(command.clone()));
    let request = Request { cwd: None, command };
    assert_eq!(Request::decode(&request.encode()), Some(request));
    for invalid in [&["paste-path"][..], &["paste-path", ""][..], &["paste-path", "a", "b"][..], &["paste-path", "a\rb"][..]] {
        assert!(matches!(parsed(invalid), Parsed::Error(_)));
    }
}

#[test]
fn url_commands_use_the_existing_instance_requests() {
    assert_eq!(parsed(&["url", "aster://profile?profileName=My%20Shell"]), Parsed::Request(Command::Profile { name: "My Shell".into() }));
    let dir = PathBuf::from("/home/me").join("work notes").to_string_lossy().into_owned();
    assert_eq!(parsed(&["url", "aster://open?path=work%20notes"]), Parsed::Request(Command::Open { dir }));
    assert!(matches!(parsed(&["url", "aster://profile?profileName=X", "extra"]), Parsed::Error(_)));
}

#[test]
fn view_resolves_paths_at_the_calling_instance() {
    let path = PathBuf::from("/home/me").join("a file.md").to_string_lossy().into_owned();
    assert_eq!(parsed(&["view", "a file.md"]), Parsed::Request(Command::View { path }));
    assert!(matches!(parsed(&["view"]), Parsed::Error(_)));
}

#[test]
fn pane_recent_and_quick_connect_arguments_round_trip() {
    assert_eq!(parsed(&["pane", "list"]), Parsed::Query(Query::PaneList));
    assert_eq!(parsed(&["pane", "list", "--json"]), Parsed::Query(Query::PaneListJson));
    for (id, window) in [("2:9", Some(2)), ("9", None)] {
        let query = Query::PaneText { window, pane: 9, lines: Some(5), raw: false };
        for options in [["--raw", "--lines", "5"], ["--lines", "5", "--raw"]] {
            assert_eq!(parsed(&[&["pane", "text", id][..], &options].concat()), Parsed::Query(Query::PaneText { window, pane: 9, lines: Some(5), raw: true }));
        }
        assert_eq!(parsed(&["pane", "text", id, "--lines", "5"]), Parsed::Query(query.clone()));
        assert_eq!(serde_json::from_str::<Query>(&serde_json::to_string(&query).unwrap()).unwrap(), query);
    }
    assert_eq!(parsed(&["recent"]), Parsed::Query(Query::Recent));
    assert_eq!(parsed(&["recent", "2"]), Parsed::Request(Command::RecentProfile { number: 2 }));
    for kind in ["ssh", "telnet", "tcp", "serial"] {
        let Parsed::Request(command) = parsed(&["quick-connect", kind, "target"]) else { panic!() };
        let request = Request { command, cwd: None };
        assert_eq!(Request::decode(&request.encode()), Some(request));
    }
    for args in [&["recent", "0"][..], &["pane", "text", "one"], &["pane", "text", "9", "--lines", "-1"], &["quick-connect", "unknown", "x"]] {
        assert!(matches!(parsed(args), Parsed::Error(_)));
    }
}
#[test]
fn task_pause_is_parsed_before_the_command_and_survives_ipc() {
    let Parsed::Request(command) = parsed(&["run", "--pause", "--", "build", "--pause"]) else { panic!() };
    assert_eq!(command, Command::Run { command: args(&["build", "--pause"]), dir: None, pause: true });
    let request = Request { command, cwd: Some("/work".into()) };
    assert_eq!(Request::decode(&request.encode()), Some(request));
    assert!(matches!(parsed(&["run", "--pause", "--"]), Parsed::Error(_)));
}

#[test]
fn control_commands_validate_targets_flags_actions_and_round_trip_on_the_wire() {
    use crate::cli_control::{Control, Target};
    let t = Target { window: Some(3), id: 8 };
    let cases = [
        (args(&["pane","send","3:8","--enter","--force","--","two words","--enter"]), Control::Send { target: t.clone(), text:"two words --enter".into(), enter:true, force:true }),
        (args(&["pane","focus","3:8"]), Control::Focus { target:t.clone() }),
        (args(&["pane","close","3:8"]), Control::Close { target:t.clone() }),
        (args(&["pane","split","3:8","--down","--profile","Build","--","task","a b"]), Control::Split { target:t.clone(), down:true, profile:Some("Build".into()), command:args(&["task","a b"]) }),
        (args(&["pane","split","3:8","--right"]), Control::Split { target:t.clone(), down:false, profile:None, command:vec![] }),
        (args(&["tab","color","3:8","none"]), Control::Color { target:t.clone(), color:None }),
        (args(&["tab","color","3:8","#a0FE58"]), Control::Color { target:t.clone(), color:Some("#a0FE58".into()) }),
        (args(&["tab","rename","3:8","Two","words"]), Control::Rename { target:t, title:"Two words".into() }),
        (args(&["action","toggle-window"]), Control::Action { id:"toggle-window".into() }),
    ];
    for (argv, op) in cases {
        let q = Query::Control(op);
        assert_eq!(parse(&argv,None), Parsed::Query(q.clone()));
        assert_eq!(serde_json::from_str::<Query>(&serde_json::to_string(&q).unwrap()).unwrap(), q);
    }
    for argv in [args(&["action","unknown"]), args(&["action","profile.example"]), args(&["pane","focus","x"]),
        args(&["pane","split","1","--right","--down"]), args(&["tab","color","0","red"]), args(&["pane","split","2","--profile"])] {
        assert!(matches!(parse(&argv,None), Parsed::Error(_)));
    }
}

#[test]
fn print_id_is_a_launch_option_and_never_consumes_child_arguments() {
    for invocation in [
        &["--print-id", "profile", "Build"][..], &["profile", "--print-id", "Build"],
        &["run", "--pause", "--print-id", "--", "build"], &["--dir", ".", "-e", "--print-id", "build"],
        &["--print-id", "-e", "build"],
    ] {
        assert!(matches!(parsed(invocation), Parsed::PrintId(_)), "{invocation:?}");
    }
    for invocation in [["run", "--", "build", "--print-id"], ["-e", "build", "--", "--print-id"]] {
        let Parsed::Request(Command::Run { command, .. }) = parsed(&invocation) else { panic!() };
        assert_eq!(command.last().unwrap(), "--print-id");
    }
}

#[test]
fn desktop_links_use_the_same_strict_parser_as_explicit_urls() {
    for url in ["aster://profile?profileName=My%20Shell", "ASTER://open?path=folder"] {
        assert_eq!(parsed(&[url]), parsed(&["url", url]));
        assert!(matches!(parsed(&[url, "extra"]), Parsed::Error(_)));
    }
    assert!(matches!(parsed(&["aster://run?command=x"]), Parsed::Error(_)));
}

#[test]
fn non_unicode_argument_returns_usage_error() {
    use std::ffi::OsString;
    #[cfg(windows)]
    let invalid = {
        use std::os::windows::ffi::OsStringExt;
        OsString::from_wide(&[0xd800])
    };
    #[cfg(target_os = "linux")]
    let invalid = {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(vec![0xff])
    };
    assert!(arguments(["aster".into(), "view".into(), invalid.clone()]).is_err());
    assert_eq!(arguments([invalid, "view".into(), "данные 🌿".into()]).unwrap(), ["view", "данные 🌿"]);
}

#[test]
fn opening_a_file_starts_in_its_folder() {
    let dir = crate::test_dir::TestDir::new("open-file");
    let file = dir.join("notes.txt");
    std::fs::write(&file, "").unwrap();
    let folder = file.parent().unwrap().to_string_lossy().into_owned();
    for args in [vec!["open".to_owned(), file.to_string_lossy().into_owned()], vec![file.to_string_lossy().into_owned()]] {
        assert_eq!(parse(&args, None), Parsed::Request(Command::Open { dir: folder.clone() }));
    }
}
