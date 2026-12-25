use super::*;
use crate::Native;
use crate::test_dir::TestDir;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};

fn answer() -> (Answer, Receiver<Result<(), Failure>>) {
    let (send, answers) = channel();
    (Answer(Arc::new(Mutex::new(Some(Box::new(move |result| send.send(result).unwrap()))))), answers)
}

#[test]
fn copies_of_executable_types_reach_only_the_text_editor() {
    use Program::{Associated, Text};
    let runs = |windows: bool| -> &[Program] { if windows == cfg!(windows) { &[Text] } else { &[Associated, Text] } };
    let cases: [(&str, &[u8], &[Program]); 17] = [
        ("run.js", b"alert(1)", runs(true)),
        ("x.py", b"print(1)", runs(true)),
        ("x.sh", b"#!/bin/sh", runs(true)),
        ("x.RB", b"puts 1", runs(true)),
        ("x.desktop", b"[Desktop Entry]", runs(false)),
        ("a.bat", b"@echo off", &[Text]),
        ("x.EXE", b"MZ\0\0", &[]),
        ("x.jar", b"PK\x03\x04\0", &[]),
        ("a.json", b"{}", &[Associated, Text]),
        ("a.md", b"# a", &[Associated, Text]),
        ("a.csv", b"1;2", &[Associated, Text]),
        ("a.svg", b"<svg/>", &[Associated, Text]),
        ("notes.txt", b"\xff\xfeh\0i\0", &[Associated, Text]),
        ("a.png", b"\x89PNG\r\n\x1a\n\0", &[Associated]),
        ("a.pdf", b"%PDF-1.7\n", &[Associated]),
        ("empty", b"", &[Associated, Text]),
        ("data.bin", b"\0", &[Associated]),
    ];
    for (name, head, expected) in cases {
        let executable = <Native as Platform>::executable_type(Path::new(name));
        assert_eq!(programs(is_text(head), executable, true), expected, "{name}");
        let known: Vec<_> = expected.iter().copied().filter(|program| !is_text(head) || *program == Text).collect();
        assert_eq!(programs(is_text(head), executable, false), known, "{name}");
    }
}

#[test]
fn a_binary_copy_of_an_executable_type_is_refused() {
    let dir = TestDir::new("edit-refused");
    let copy = dir.join("run.exe");
    std::fs::write(&copy, "MZ\0\0").unwrap();
    assert!(<Native as Platform>::executable_type(&copy));
    let (send, answers) = channel();
    open::<Native>(copy, String::new(), move |result| send.send(result).unwrap());
    assert!(matches!(answers.recv().unwrap(), Err(Failure::Refused)));
}

#[test]
fn the_text_editor_opens_what_the_associated_program_could_not() {
    fn editor(path: &str) -> Option<Child> {
        assert_eq!(path, "notes.md");
        Command::new(std::env::current_exe().unwrap()).arg("--list").stdout(Stdio::null()).spawn().ok()
    }
    let failed = |_: &str, done: Completion| done(Err(io::Error::other("no program")));
    let (reply, answers) = answer();
    associate("notes.md", Some(editor), &reply, failed);
    assert!(answers.recv().unwrap().is_ok());
    let (reply, answers) = answer();
    associate("notes.md", Some(|_| None), &reply, failed);
    assert!(matches!(answers.recv().unwrap(), Err(Failure::Launch(error)) if error.to_string() == "no program"));
    let (reply, answers) = answer();
    associate("photo.png", None, &reply, failed);
    assert!(matches!(answers.recv().unwrap(), Err(Failure::Launch(_))));
    let (reply, answers) = answer();
    associate("notes.md", Some(|_| panic!("the program has already opened the file")), &reply, |_, done| done(Ok(())));
    assert!(answers.recv().unwrap().is_ok());
}

#[test]
fn an_editor_that_reports_an_error_is_told_apart_from_a_failed_launch() {
    let dir = TestDir::new("edit-open");
    let copy = PathBuf::from(dir.to_str().unwrap().trim_start_matches(r"\\?\")).join("run.js");
    std::fs::write(&copy, "alert(1)").unwrap();
    let editor = std::env::current_exe().unwrap();
    for (editor, opened) in [(editor.clone(), true), (editor.with_file_name("missing-editor"), false)] {
        let (send, answers) = channel();
        let template = format!("\"{}\" --unknown-option {{path}}", editor.to_str().unwrap());
        open::<Native>(copy.clone(), template, move |result| send.send(result).unwrap());
        let failure = answers.recv().unwrap().unwrap_err();
        assert!(matches!(failure, Failure::Editor(_)) == opened && matches!(failure, Failure::Launch(_)) != opened, "{failure:?}");
        assert!(answers.recv().is_err());
    }
}
