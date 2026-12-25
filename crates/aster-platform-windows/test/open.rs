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
    for name in ["a.exe", "A.BAT", "a.cmd", "a.js", "a.vbs", "a.lnk", "a.url", "a.hta", "a.reg", "a.ps1", "a.msi", "a.py", "a.jar", ".exe"] {
        assert!(executable_type(std::path::Path::new(name)), "{name}");
    }
    for name in ["a", "a.txt", "a.html", "a.docx", "a.png", "a.json", "a.exe.txt"] {
        assert!(!executable_type(std::path::Path::new(name)), "{name}");
    }
}
