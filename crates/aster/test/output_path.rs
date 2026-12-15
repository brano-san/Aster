use super::*;

#[test]
fn file_urls_only_resolve_local_paths() {
    let (uri, expected) = if cfg!(windows) {
        ("localhost/C:/work/tree%20name/main.rs", "C:/work/tree name/main.rs")
    } else {
        ("localhost/work/tree%20name/main.rs", "/work/tree name/main.rs")
    };
    assert_eq!(local_uri(uri).as_deref(), Some(Path::new(expected)));
    if let Some(host) = crate::sync::local_hostname() {
        assert_eq!(local_uri(&uri.replacen("localhost", &host, 1)).as_deref(), Some(Path::new(expected)));
    }
    assert!(local_uri("remote.example/work/main.rs").is_none());
    assert!(local_uri("/work/bad%zz").is_none());
}

#[test]
fn wsl_mount_paths_map_to_drive_letters() {
    assert_eq!(wsl_mount_path("/mnt/c/work/main.rs"), Some(PathBuf::from(r"C:\work\main.rs")));
    assert_eq!(wsl_mount_path("/mnt/d"), Some(PathBuf::from(r"D:\")));
    assert_eq!(wsl_mount_path("/mnt/wsl/x"), None);
    assert_eq!(wsl_mount_path("/home/me/x"), None);
}

#[cfg(windows)]
#[test]
fn wsl_mount_paths_resolve_on_windows() {
    assert_eq!(resolve(PathBuf::from("/mnt/c/work/main.rs"), None), Some(PathBuf::from(r"C:\work\main.rs")));
}

#[cfg(windows)]
#[test]
fn output_paths_reject_device_remote_and_stream_names() {
    assert!(local_windows_path(Path::new(r"C:\work\main.rs")));
    assert!(!local_windows_path(Path::new(r"\\remote\share\main.rs")));
    assert!(!local_windows_path(Path::new(r"\\?\GLOBALROOT\Device\NamedPipe\something")));
    assert!(!local_windows_path(Path::new(r"C:\work\main.rs:secret")));
    assert!(display_path(Path::new(r"\\?\UNC\remote\share\main.rs")).is_none());
    assert_eq!(display_path(Path::new(r"\\?\C:\work\main.rs")), Some(r"C:\work\main.rs"));
}

#[test]
fn editor_worker_waits_and_reports_launch_failures() {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().unwrap();
    for arg in ["--list", "--invalid-test-option"] {
        let (send, response) = std::sync::mpsc::channel();
        let exe = exe.clone();
        aster_platform::open_queue::launch(move || {
            Command::new(exe).arg(arg).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(Some)
        }, Box::new(move |result| send.send(result).unwrap()));
        assert_eq!(response.recv().unwrap().is_ok(), arg == "--list");
    }
    assert!(Command::new(exe.join("missing")).spawn().is_err());
}
