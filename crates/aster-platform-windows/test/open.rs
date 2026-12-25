use super::*;

#[test]
fn resources_open_off_thread_in_submission_order() {
    let (tx, rx) = std::sync::mpsc::channel();
    let queue = Queue::new(initialize, |target| Err(io::Error::other(target.to_owned())));
    for path in ["first path", "second path"] {
        let reply = tx.clone();
        queue.submit(path, Box::new(move |result| reply.send((std::thread::current().id(), result.unwrap_err().to_string())).unwrap()));
    }
    drop(tx);
    drop(queue);
    let calls: Vec<_> = rx.into_iter().collect();
    assert_eq!(calls.len(), 2);
    assert_ne!(calls[0].0, std::thread::current().id());
    assert_eq!(calls[0].0, calls[1].0);
    assert_eq!((&*calls[0].1, &*calls[1].1), ("first path", "second path"));
}

#[test]
fn file_types_that_run_programs_are_recognized() {
    for name in ["a.exe", "A.BAT", "a.cmd", "a.js", "a.vbs", "a.lnk", "a.url", "a.hta", "a.reg", "a.ps1", "a.msi", "a.py", "a.pyc", "a.jar", "a.rdp", "a.wsb", "a.diagcfg", "a.diagpkg", ".exe", "a.sh", "a.bash", "a.zsh", "a.RB", "a.rbw", "a.pl", "a.php", "a.tcl", "a.lua", "a.ahk", "a.au3", "a.R", "a.ps1xml", "a.psm1", "a.csx", "a.fsx", "a.application", "a.xll"] {
        assert!(executable_type(std::path::Path::new(name)), "{name}");
    }
    for name in ["a", "a.txt", "a.html", "a.docx", "a.png", "a.json", "a.md", "a.csv", "a.svg", "a.toml", "a.rs", "a.exe.txt"] {
        assert!(!executable_type(std::path::Path::new(name)), "{name}");
    }
}

#[test]
fn a_type_without_a_program_is_recognized() {
    assert!(has_association(std::path::Path::new("a.exe")));
    for name in ["Makefile", "a.aster-unknown-type"] {
        assert!(!has_association(std::path::Path::new(name)), "{name}");
    }
}
