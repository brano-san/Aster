use super::*;
use crate::Native;
use crate::test_dir::TestDir;

#[test]
fn copies_of_executable_types_reach_only_editors() {
    use Program::{Associated, Configured, Text};
    let cases: [(&str, &[u8], &[Program]); 9] = [
        ("run.js", b"alert(1)", if cfg!(windows) { &[Text] } else { &[Text, Associated] }),
        ("a.bat", b"@echo off", if cfg!(windows) { &[Text] } else { &[Text, Associated] }),
        ("x.py", b"print(1)", if cfg!(windows) { &[Text] } else { &[Text, Associated] }),
        ("x.EXE", b"MZ\0\0", &[]),
        ("x.jar", b"PK\x03\x04\0", &[]),
        ("x.desktop", b"[Desktop Entry]", if cfg!(windows) { &[Text, Associated] } else { &[Text] }),
        ("a.png", b"\x89PNG\r\n\x1a\n\0", &[Associated]),
        ("a.pdf", b"%PDF-1.7\n", &[Associated]),
        ("notes.txt", b"\xff\xfeh\0i\0", &[Text, Associated]),
    ];
    for (name, head, expected) in cases {
        let executable = <Native as Platform>::executable_type(Path::new(name));
        assert_eq!(programs(false, is_text(head), executable), expected, "{name}");
        assert_eq!(programs(true, is_text(head), executable), [Configured], "{name}");
    }
}

#[test]
fn an_editor_that_reports_an_error_is_told_apart_from_a_failed_launch() {
    let dir = TestDir::new("edit-open");
    let copy = PathBuf::from(dir.to_str().unwrap().trim_start_matches(r"\\?\")).join("run.js");
    std::fs::write(&copy, "alert(1)").unwrap();
    let editor = std::env::current_exe().unwrap();
    for (editor, opened) in [(editor.clone(), true), (editor.with_file_name("missing-editor"), false)] {
        let (send, answers) = std::sync::mpsc::channel();
        let template = format!("\"{}\" --unknown-option {{path}}", editor.to_str().unwrap());
        open::<Native>(copy.clone(), template, move |result, opened| send.send((result.is_err(), opened)).unwrap());
        assert_eq!(answers.recv().unwrap(), (true, opened));
        assert!(answers.recv().is_err());
    }
}
