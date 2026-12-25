use tokio::sync::Notify;
use super::*;
use crate::console::Input;
use crate::test_server::*;

#[test]
fn remote_paths_join_and_split_like_posix() {
    assert_eq!(join("/home/ann", "a.txt"), "/home/ann/a.txt");
    assert_eq!(join("/", "etc"), "/etc");
    assert_eq!(join(".", "x"), "x");
    assert_eq!(parent("/home/ann/"), "/home");
    assert_eq!(parent("/etc"), "/");
    assert_eq!(parent("/"), "/");
    assert_eq!(parent("notes"), ".");
    assert_eq!(file_name("/var/log/syslog"), "syslog");
}

#[test]
fn remote_names_become_safe_local_names() {
    for name in ["Con", "PRN .data", "Aux", "nul.log", "cOnIn$", "CONOUT$.txt", "COM0", "lpT¹", "Com².bin", "LPT³", "LPT9"] {
        assert_eq!(safe_name(name, true), format!("_{name}"));
    }
    assert_eq!(safe_name("COM10.png", true), "COM10.png");
    assert_eq!(safe_name("a:b?.log", true), "a_b_.log");
    assert_eq!(safe_name("trailing. ", true), "trailing");
    assert_eq!(local_name("/tmp/notes.txt"), "notes.txt");
    assert_eq!(local_name("/"), "download");
    for name in ["a:b?.log", "aux", "trailing. ", r"dev\x2ddisk"] { assert_eq!(safe_name(name, false), name); }
    for name in ["", ".", ".."] { assert_eq!(safe_name(name, false), "download"); }
    assert_eq!(safe_name("a/b\0c\u{1b}d\n", false), "a_b_c_d_");
}

#[test]
fn an_existing_local_file_gets_a_numbered_name() {
    let dir = temp_ssh_dir();
    assert_eq!(unique(&dir, "a.txt").unwrap(), dir.join("a.txt"));
    std::fs::write(dir.join("a.txt"), "1").unwrap();
    std::fs::write(dir.join("a (1).txt"), "2").unwrap();
    assert_eq!(unique(&dir, "a.txt").unwrap(), dir.join("a (2).txt"));
    std::fs::write(dir.join("Makefile"), "").unwrap();
    assert_eq!(unique(&dir, "Makefile").unwrap(), dir.join("Makefile (1)"));
    std::fs::write(dir.join(".bashrc"), "").unwrap();
    assert_eq!(unique(&dir, ".bashrc").unwrap(), dir.join(".bashrc (1)"));
}

#[test]
fn folders_come_first_then_names_ignoring_case() {
    let e = |name: &str, dir: bool| Entry { name: name.into(), dir, link: false, size: 0, modified: None, mode: None };
    let mut list = vec![e("b.txt", false), e("Zed", true), e("A.txt", false), e("apps", true)];
    sort(&mut list);
    let names: Vec<_> = list.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["apps", "Zed", "A.txt", "b.txt"]);
}

fn logged_in(port: u16) -> Pane {
    let mut pane = connect_to(port, temp_ssh_dir());
    pane.wait_for("(yes/no)? ");
    pane.send("yes\r");
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("welcome");
    pane
}

fn ask(pane: &Pane, request: Request) {
    pane.conn.input.send(Input::Sftp(request)).unwrap();
}

fn answer(pane: &Pane) -> Reply {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let reply = pane.conn.files.recv_deadline(deadline).expect("an SFTP reply within 30 seconds");
        if !matches!(reply, Reply::Progress { .. }) {
            return reply;
        }
    }
}

#[test]
fn a_dead_connection_ends_a_download_long_before_the_reply_timeout() {
    let remote = temp_ssh_dir();
    std::fs::write(remote.join("big"), vec![7; 8 * 1024 * 1024]).unwrap();
    let (port, _server_port) = serve_files(Some(remote));
    let stalled = Arc::<std::sync::atomic::AtomicBool>::default();
    let links = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let link = crate::test_server::Link { rate: Some(2 * 1024 * 1024), delay: Duration::ZERO, stalled: stalled.clone() };
    let entry = links.block_on(link.to(port));
    let mut req = request(format!("ann@127.0.0.1:{entry}"), temp_ssh_dir());
    req.verify_host_keys = false;
    req.profile.keepalive_ms = Some(200);
    req.profile.keepalive_count = Some(3);
    let mut pane = Pane { conn: crate::client::start(req), seen: String::new() };
    pane.wait_for("password: ");
    pane.send("secret\r");
    pane.wait_for("welcome");
    ask(&pane, Request::Download { id: 5, remote: "/big".into(), dir: temp_ssh_dir(), choice: Collision::KeepBoth });
    assert!(matches!(pane.conn.files.recv_timeout(Duration::from_secs(10)).unwrap(), Reply::Progress { id: 5, .. }));
    let started = std::time::Instant::now();
    stalled.store(true, std::sync::atomic::Ordering::Relaxed);
    let reply = answer(&pane);
    assert!(matches!(reply, Reply::Failed { id: Some(5), .. }), "{reply:?}");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}

#[test]
fn opening_a_link_follows_the_target_type() {
    use russh_sftp::protocol::*;
    struct Links(Fs);
    impl russh_sftp::server::Handler for Links {
        type Error = StatusCode;
        fn unimplemented(&self) -> Self::Error { StatusCode::OpUnsupported }
        async fn stat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
            self.0.stat(id, path).await
        }
        async fn lstat(&mut self, id: u32, _: String) -> Result<Attrs, Self::Error> {
            let mut attrs = FileAttributes::empty();
            attrs.permissions = Some(0o120777);
            Ok(Attrs { id, attrs })
        }
        async fn realpath(&mut self, id: u32, path: String) -> Result<Name, Self::Error> {
            self.0.realpath(id, path).await
        }
        async fn opendir(&mut self, id: u32, path: String) -> Result<Handle, Self::Error> {
            self.0.opendir(id, path).await
        }
        async fn readdir(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle) -> Result<Name, Self::Error> {
            self.0.readdir(id, handle).await
        }
        async fn close(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle) -> Result<Status, Self::Error> {
            self.0.close(id, handle).await
        }
    }

    let root = temp_ssh_dir();
    std::fs::create_dir(root.join("folder")).unwrap();
    std::fs::write(root.join("folder/child"), b"hello").unwrap();
    std::fs::write(root.join("file"), b"hello").unwrap();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let (client, server) = tokio::io::duplex(65_536);
        let task = tokio::spawn(russh_sftp::server::run(server, Links(Fs::new(root.clone()))));
        let files = Files::new(SftpSession::new(client).await.unwrap(), crossbeam_channel::unbounded().0);
        let cancel = Arc::new(CancellationToken::new());
        let request = Request::OpenLink { id: 20, path: "/folder".into() };
        assert!(matches!(files.run(&request, &cancel, None).await, Ok(Reply::Listing { id: 20, path, entries }) if path == "/folder" && entries[0].name == "child"));
        let request = Request::OpenLink { id: 21, path: "/file".into() };
        assert_eq!(files.run(&request, &cancel, None).await.unwrap(), Reply::LinkFile { id: 21, path: "/file".into() });
        let request = Request::OpenLink { id: 22, path: "/broken".into() };
        assert!(files.run(&request, &cancel, None).await.is_err());
        task.abort();
        let _ = task.await;
    });
}

#[test]
fn cancelling_a_directory_download_removes_the_partial_copy() {
    let root = temp_ssh_dir();
    std::fs::create_dir(root.join("folder")).unwrap();
    std::fs::write(root.join("folder/large"), vec![1; 2_000_000]).unwrap();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let (client, server) = tokio::io::duplex(65_536);
        let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(root.clone())));
        let session = SftpSession::new(client).await.unwrap();
        let target = root.join("local");
        let cancel = CancellationToken::new();
        let mut progress = |done, _| {
            assert!(done > 0);
            cancel.cancel();
        };
        let result = crate::sftp_tree::download_with_cancel(&session, "/folder", &target, &mut progress, Some(&cancel), None).await;
        assert_eq!(result.unwrap_err(), "cancelled");
        assert!(!target.join("folder").exists());
        task.abort();
        let _ = task.await;
    });
}

#[test]
fn clipboard_upload_returns_the_reserved_remote_name_after_writing_the_entire_image() {
    let dir = temp_ssh_dir();
    let local = dir.join("aster-paste-123.png");
    let remote = dir.join("remote");
    std::fs::create_dir_all(remote.join("tmp")).unwrap();
    let bytes = vec![37; 75000];
    std::fs::write(&local, &bytes).unwrap();
    std::fs::write(remote.join("tmp/aster-paste-123.png"), b"keep").unwrap();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let (client, server) = tokio::io::duplex(65536);
        let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(remote.clone())));
        let files = Files::new(SftpSession::new(client).await.unwrap(), crossbeam_channel::unbounded().0);
        let result = files.run(&Request::PasteImage { id: 8, local }, &Arc::new(CancellationToken::new()), None).await.unwrap();
        assert_eq!(result, Reply::Uploaded { id: 8, remote: "/tmp/aster-paste-123 (1).png".into() });
        assert_eq!(std::fs::read(remote.join("tmp/aster-paste-123 (1).png")).unwrap(), bytes);
        assert_eq!(std::fs::read(remote.join("tmp/aster-paste-123.png")).unwrap(), b"keep");
        task.abort();
        let _ = task.await;
    });
}

#[test]
fn simultaneous_uploads_with_the_same_name_never_overwrite_the_winner() {
    let root = temp_ssh_dir();
    let left = root.join("left/file");
    let right = root.join("right/file");
    let remote = root.join("remote");
    for path in [&left, &right] { std::fs::create_dir(path.parent().unwrap()).unwrap(); }
    std::fs::create_dir(&remote).unwrap();
    std::fs::write(&left, b"left").unwrap();
    std::fs::write(&right, b"right").unwrap();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let (client, server) = tokio::io::duplex(65_536);
        let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(remote.clone())));
        let files = Files::new(SftpSession::new(client).await.unwrap(), crossbeam_channel::unbounded().0);
        let cancel = CancellationToken::new();
        let (first, second) = tokio::join!(files.upload(1, &left, "/", &cancel, Collision::Ask, false), files.upload(2, &right, "/", &cancel, Collision::Ask, false));
        let won = matches!(first, Ok(Reply::Uploaded { .. }));
        assert_ne!(won, matches!(second, Ok(Reply::Uploaded { .. })));
        assert!(matches!(if won { second } else { first }, Ok(Reply::UploadCollision { .. })));
        let expected = if won { b"left".as_slice() } else { b"right".as_slice() };
        assert_eq!(std::fs::read(remote.join("file")).unwrap(), expected);
        task.abort();
        let _ = task.await;
    });
}

#[test]
fn files_are_listed_downloaded_uploaded_and_managed_over_the_same_connection() {
    let remote = temp_ssh_dir();
    std::fs::write(remote.join("a.txt"), "hello").unwrap();
    std::fs::create_dir(remote.join("docs")).unwrap();
    let (port, _server_port) = serve_files(Some(remote.clone()));
    let pane = logged_in(port);

    ask(&pane, Request::List { id: 17, paths: vec!["/missing".into(), String::new()] });
    let Reply::Listing { id, path, entries } = answer(&pane) else { panic!("no listing") };
    assert_eq!(id, 17);
    assert_eq!(path, "/");
    let names: Vec<_> = entries.iter().map(|e| (e.name.as_str(), e.dir)).collect();
    assert_eq!(names, [("docs", true), ("a.txt", false)]);
    assert_eq!(entries[1].size, 5);
    assert!(entries[1].modified.is_some());

    let downloads = temp_ssh_dir();
    ask(&pane, Request::Download { id: 1, remote: "/a.txt".into(), dir: downloads.clone(), choice: aster_proto::download::Collision::Ask });
    assert_eq!(answer(&pane), Reply::Downloaded { id: 1, local: downloads.join("a.txt") });
    ask(&pane, Request::Download { id: 2, remote: "/a.txt".into(), dir: downloads.clone(), choice: aster_proto::download::Collision::Ask });
    assert_eq!(answer(&pane), Reply::Collision { id: 2, local: downloads.join("a.txt"), replaceable: true });
    ask(&pane, Request::Download { id: 2, remote: "/a.txt".into(), dir: downloads.clone(), choice: aster_proto::download::Collision::KeepBoth });
    assert_eq!(answer(&pane), Reply::Downloaded { id: 2, local: downloads.join("a (1).txt") });
    assert_eq!(std::fs::read_to_string(downloads.join("a (1).txt")).unwrap(), "hello");

    let local = downloads.join("big.bin");
    let body: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&local, &body).unwrap();
    ask(&pane, Request::Upload { id: 3, local: local.clone(), dir: "/docs".into(), choice: Collision::Ask });
    let mut progressed = false;
    let done = loop {
        match pane.conn.files.recv_timeout(std::time::Duration::from_secs(10)).unwrap() {
            Reply::Progress { id: 3, done, total } => {
                assert_eq!(total, body.len() as u64);
                progressed |= done > 0;
            }
            other => break other,
        }
    };
    assert_eq!(done, Reply::Uploaded { id: 3, remote: "/docs/big.bin".into() });
    assert!(progressed);
    assert_eq!(std::fs::read(remote.join("docs").join("big.bin")).unwrap(), body);
    std::fs::write(&local, b"new").unwrap();
    for (choice, expected) in [(Collision::Ask, None), (Collision::KeepBoth, Some("big (1).bin")), (Collision::Overwrite, Some("big.bin"))] {
        ask(&pane, Request::Upload { id: 4, local: local.clone(), dir: "/docs".into(), choice });
        if let Some(name) = expected {
            assert_eq!(answer(&pane), Reply::Uploaded { id: 4, remote: format!("/docs/{name}") });
            assert_eq!(std::fs::read(remote.join("docs").join(name)).unwrap(), b"new");
        } else {
            assert_eq!(answer(&pane), Reply::UploadCollision { id: 4, remote: "/docs/big.bin".into(), replaceable: true });
        }
        if choice != Collision::Overwrite { assert_eq!(std::fs::read(remote.join("docs/big.bin")).unwrap(), body); }
    }

    ask(&pane, Request::Mkdir { path: "/new".into() });
    assert_eq!(answer(&pane), Reply::Changed { dir: "/".into() });
    ask(&pane, Request::Rename { from: "/new".into(), to: "/renamed".into() });
    assert_eq!(answer(&pane), Reply::Changed { dir: "/".into() });
    assert!(remote.join("renamed").is_dir());
    ask(&pane, Request::Remove { path: "/renamed".into(), dir: true });
    assert_eq!(answer(&pane), Reply::Changed { dir: "/".into() });
    ask(&pane, Request::Remove { path: "/a.txt".into(), dir: false });
    assert_eq!(answer(&pane), Reply::Changed { dir: "/".into() });
    assert!(!remote.join("a.txt").exists());

    ask(&pane, Request::Download { id: 5, remote: "/missing".into(), dir: downloads.clone(), choice: aster_proto::download::Collision::Ask });
    assert!(matches!(answer(&pane), Reply::Failed { id: Some(5), .. }));
    assert!(!downloads.join("missing").exists(), "a failed download leaves nothing behind");
    pane.send("exit\r");
    assert_eq!(pane.exit(), 7);
}

#[test]
fn a_server_without_sftp_reports_it_once_asked() {
    let (port, _server_port) = serve();
    let pane = logged_in(port);
    ask(&pane, Request::List { id: 11, paths: vec![String::new()] });
    assert!(matches!(answer(&pane), Reply::NavigationFailed { id: 11, error } if error.contains("SFTP")));
}

#[cfg(windows)]
#[test]
#[ignore = "requires the Windows application and an explicit capture path"]
fn capture_upload_collision_on_a_local_server() {
    let exe = std::env::var_os("ASTER_SSH_CAPTURE_EXE").unwrap();
    let shot = PathBuf::from(std::env::var_os("ASTER_CAPTURE").unwrap());
    let scratch = shot.parent().unwrap().join("A2");
    let remote = scratch.join("remote");
    let config = scratch.join("Aster");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::create_dir_all(&remote).unwrap();
    let name = "settings.txt";
    let local = scratch.join(name);
    std::fs::write(&local, b"local").unwrap();
    std::fs::write(remote.join(name), b"remote").unwrap();
    let (port, _server_port) = serve_files(Some(remote));
    std::fs::write(config.join("config.toml"), format!("[appearance]\nlanguage = 'ru'\n[ssh]\nverify-host-keys = false\nremember-passwords = false\n[[profiles]]\nid = 'custom:capture'\nname = 'SFTP'\nssh = 'ann@127.0.0.1:{port}'\n[profiles.ssh-options]\nauth = 'password'\nreuse-session = false\n")).unwrap();
    let keys = format!(";Wait;Wait;'secret;Enter;Wait;Ctrl+Shift+O;Wait;Ctrl+U;'{};Enter;Wait", local.display());
    let exit = std::process::Command::new(exe).env("APPDATA", &scratch).env("USERPROFILE", &scratch)
        .env("ASTER_CAPTURE_KEYS", keys).env("ASTER_CAPTURE_MS", "10500").env("ASTER_CAPTURE_SIZE", "1100,700")
        .args(["profile", "SFTP"]).status().unwrap();
    assert!(exit.success() && shot.is_file());
}

#[test]
fn a_file_edited_locally_is_uploaded_after_each_save_until_editing_stops() {
    let remote = temp_ssh_dir();
    std::fs::write(remote.join("conf.ini"), "a=1").unwrap();
    let (port, _server_port) = serve_files(Some(remote.clone()));
    let pane = logged_in(port);
    let scratch = temp_ssh_dir();
    ask(&pane, Request::Edit { id: 9, remote: "/conf.ini".into(), dir: scratch.clone() });
    let Reply::Editing { id: 9, local } = answer(&pane) else { panic!("no editing reply") };
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "a=1");
    assert!(local.starts_with(&scratch));

    std::fs::write(&local, "a=2\nb=3").unwrap();
    assert_eq!(answer(&pane), Reply::Saved { id: 9, atomic: true, remote: "/conf.ini".into() });
    assert_eq!(std::fs::read_to_string(remote.join("conf.ini")).unwrap(), "a=2\nb=3");

    std::fs::write(&local, "a=4").unwrap();
    assert_eq!(answer(&pane), Reply::Saved { id: 9, atomic: true, remote: "/conf.ini".into() });
    assert_eq!(std::fs::read_to_string(remote.join("conf.ini")).unwrap(), "a=4");

    ask(&pane, Request::Cancel { id: 9 });
    assert_eq!(answer(&pane), Reply::Failed { id: Some(9), error: "cancelled".into() });
    std::fs::write(&local, "a=5").unwrap();
    assert_eq!(std::fs::read_to_string(remote.join("conf.ini")).unwrap(), "a=4", "nothing is uploaded after editing stops");
}

#[cfg(target_os = "linux")]
#[test]
fn a_file_is_not_copied_for_editing_into_a_directory_open_to_others() {
    use std::os::unix::fs::PermissionsExt;
    let remote = temp_ssh_dir();
    std::fs::write(remote.join("conf.ini"), "secret").unwrap();
    let (port, _server_port) = serve_files(Some(remote));
    let pane = logged_in(port);
    let scratch = temp_ssh_dir();
    std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o755)).unwrap();
    ask(&pane, Request::Edit { id: 9, remote: "/conf.ini".into(), dir: scratch.clone() });
    let reply = answer(&pane);
    assert!(matches!(reply, Reply::Failed { id: Some(9), .. }), "{reply:?}");
    assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);
}

#[test]
fn publish_preserves_the_original_on_failed_write_or_install_and_cleans_up() {
    let local = temp_ssh_dir().join("changed");
    std::fs::write(&local, b"replacement").unwrap();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        for fault in [PublishFault::Write, PublishFault::Install, PublishFault::Overwrite] {
            let remote = temp_ssh_dir();
            std::fs::write(remote.join("conf"), b"original").unwrap();
            let mut fs = Fs::new(remote.clone());
            fs.publish_fault = Some(fault);
            let (client, server) = tokio::io::duplex(65536);
            let task = tokio::spawn(russh_sftp::server::run(server, fs));
            let files = Files::new(SftpSession::new(client).await.unwrap(), crossbeam_channel::unbounded().0);
            let result = files.put(tokio::fs::File::open(&local).await.unwrap(), "/conf", &CancellationToken::new()).await;
            let success = fault == PublishFault::Overwrite;
            assert_eq!(std::fs::read(remote.join("conf")).unwrap(), if success { &b"replacement"[..] } else { &b"original"[..] });
            assert_eq!(result.is_ok(), success, "{result:?}");
            assert_eq!(std::fs::read_dir(remote).unwrap().count(), 1);
            task.abort();
            let _ = task.await;
        }
    });
}

#[test]
fn edits_with_the_same_size_and_modification_time_are_uploaded() {
    let remote = temp_ssh_dir();
    let original = remote.join("conf.ini");
    std::fs::write(&original, "a=1").unwrap();
    let (port, _server_port) = serve_files(Some(remote));
    let pane = logged_in(port);
    ask(&pane, Request::Edit { id: 1, remote: "/conf.ini".into(), dir: temp_ssh_dir() });
    let Reply::Editing { id: 1, local } = answer(&pane) else { panic!("no editing reply") };
    let modified = std::fs::metadata(&local).unwrap().modified().unwrap();
    let replacement = local.with_extension("tmp");
    for body in ["a=2", "a=3"] {
        std::fs::write(&replacement, body).unwrap();
        std::fs::File::options().write(true).open(&replacement).unwrap().set_modified(modified).unwrap();
        std::fs::rename(&replacement, &local).unwrap();
        assert_eq!(std::fs::metadata(&local).unwrap().modified().unwrap(), modified);
        assert_eq!(answer(&pane), Reply::Saved { id: 1, atomic: true, remote: "/conf.ini".into() });
        assert_eq!(std::fs::read_to_string(&original).unwrap(), body);
    }
    ask(&pane, Request::Cancel { id: 1 });
    assert_eq!(answer(&pane), Reply::Failed { id: Some(1), error: "cancelled".into() });
}

#[test]
fn folders_download_upload_and_delete_with_their_contents() {
    let remote = temp_ssh_dir();
    std::fs::create_dir_all(remote.join("site").join("css")).unwrap();
    std::fs::write(remote.join("site").join("index.html"), "<h1>hi</h1>").unwrap();
    std::fs::write(remote.join("site").join("css").join("a.css"), "body{}").unwrap();
    let (port, _server_port) = serve_files(Some(remote.clone()));
    let pane = logged_in(port);
    let downloads = temp_ssh_dir();
    ask(&pane, Request::Download { id: 1, remote: "/site".into(), dir: downloads.clone(), choice: aster_proto::download::Collision::Ask });
    assert_eq!(answer(&pane), Reply::Downloaded { id: 1, local: downloads.join("site") });
    assert_eq!(std::fs::read_to_string(downloads.join("site").join("css").join("a.css")).unwrap(), "body{}");

    ask(&pane, Request::Upload { id: 2, local: downloads.join("site"), dir: "/backup".into(), choice: Collision::Ask });
    assert!(matches!(answer(&pane), Reply::Failed { id: Some(2), .. }), "the target folder must exist");
    std::fs::create_dir(remote.join("backup")).unwrap();
    ask(&pane, Request::Upload { id: 3, local: downloads.join("site"), dir: "/backup".into(), choice: Collision::Ask });
    assert_eq!(answer(&pane), Reply::Uploaded { id: 3, remote: "/backup/site".into() });
    assert_eq!(std::fs::read_to_string(remote.join("backup").join("site").join("index.html")).unwrap(), "<h1>hi</h1>");

    ask(&pane, Request::Remove { path: "/site".into(), dir: true });
    assert_eq!(answer(&pane), Reply::Changed { dir: "/".into() });
    assert!(!remote.join("site").exists(), "a non-empty folder is removed with its contents");

    ask(&pane, Request::Chmod { path: "/backup".into(), mode: 0o700, recursive: true });
    assert_eq!(answer(&pane), Reply::Changed { dir: "/".into() });
}

#[test]
fn save_back_preserves_identity_permissions_and_recovery_files() {
    use PublishFault::*;
    let local = temp_ssh_dir().join("changed");
    std::fs::write(&local, b"new").unwrap();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        for fault in [DirectoryDenied, ForeignOwner, ReadOnly, Cleanup, Restore, NewMode] {
            let root = temp_ssh_dir();
            let target = root.join("conf");
            if fault != NewMode { std::fs::write(&target, b"original").unwrap(); }
            let alias = root.join("alias");
            if matches!(fault, DirectoryDenied | ForeignOwner) { std::fs::hard_link(&target, &alias).unwrap(); }
            let mut fs = Fs::new(root.clone());
            fs.publish_fault = Some(fault);
            let (client, server) = tokio::io::duplex(65536);
            let task = tokio::spawn(russh_sftp::server::run(server, fs));
            let files = Files::new(SftpSession::new(client).await.unwrap(), crossbeam_channel::unbounded().0);
            let result = files.put(tokio::fs::File::open(&local).await.unwrap(), "/conf", &CancellationToken::new()).await;
            let backup = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).find(|p| p.file_name().unwrap().to_string_lossy().contains(".aster-backup-"));
            match fault {
                ReadOnly => {
                    assert!(result.is_err());
                    assert_eq!(std::fs::read(&target).unwrap(), b"original");
                }
                Restore => {
                    let backup = backup.unwrap();
                    assert!(result.unwrap_err().message.contains(&*backup.file_name().unwrap().to_string_lossy()));
                    assert_eq!(std::fs::read(backup).unwrap(), b"original");
                }
                _ => {
                    assert_eq!(result.unwrap(), fault == NewMode);
                    assert_eq!(std::fs::read(&target).unwrap(), b"new");
                    if alias.exists() { assert_eq!(std::fs::read(alias).unwrap(), b"new"); }
                    if fault == Cleanup { assert_eq!(std::fs::read(backup.unwrap()).unwrap(), b"original"); }
                }
            }
            task.abort();
            let _ = task.await;
        }
    });
}

async fn next_edit_reply(receive: &crossbeam_channel::Receiver<Reply>) -> Reply {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(reply) = receive.try_recv() {
                if !matches!(reply, Reply::Progress { .. }) { return reply; }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }).await.unwrap()
}

#[test]
fn edit_watch_retries_a_busy_destination_without_another_edit() {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let root = temp_ssh_dir();
        std::fs::write(root.join("conf"), "old").unwrap();
        let (client, server) = tokio::io::duplex(65536);
        let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(root.clone())));
        let (send, receive) = crossbeam_channel::unbounded();
        let files = Files::new(SftpSession::new(client).await.unwrap(), send);
        files.handle(Request::Edit { id: 8, remote: "/conf".into(), dir: temp_ssh_dir() });
        let Reply::Editing { local, .. } = next_edit_reply(&receive).await else { panic!("expected editing") };
        let held = files.reserve_write("/conf").unwrap();
        std::fs::write(&local, "first edit").unwrap();
        let error = next_edit_reply(&receive).await;
        assert!(matches!(error, Reply::SaveFailed { id: 8, error } if error.contains("upload in progress")));
        drop(held);
        assert!(matches!(next_edit_reply(&receive).await, Reply::Saved { id: 8, .. }));
        assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"first edit");
        files.handle(Request::Cancel { id: 8 });
        assert!(matches!(next_edit_reply(&receive).await, Reply::Failed { id: Some(8), .. }));
        task.abort();
        let _ = task.await;
    });
}

#[test]
fn overwrite_upload_preserves_the_file_when_replacement_is_unavailable() {
    let local = temp_ssh_dir().join("conf");
    std::fs::write(&local, b"uploaded").unwrap();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        for fault in [PublishFault::ForeignOwner, PublishFault::DirectoryDenied] {
            let root = temp_ssh_dir();
            std::fs::write(root.join("conf"), b"original").unwrap();
            std::fs::hard_link(root.join("conf"), root.join("alias")).unwrap();
            let mut fs = Fs::new(root.clone());
            fs.publish_fault = Some(fault);
            let (client, server) = tokio::io::duplex(65536);
            let task = tokio::spawn(russh_sftp::server::run(server, fs));
            let files = Files::new(SftpSession::new(client).await.unwrap(), crossbeam_channel::unbounded().0);
            let reply = files.upload(3, &local, "/", &CancellationToken::new(), Collision::Overwrite, false).await.unwrap();
            assert_eq!(reply, Reply::Uploaded { id: 3, remote: "/conf".into() });
            assert_eq!(std::fs::read(root.join("alias")).unwrap(), b"uploaded");
            assert_eq!(std::fs::read_dir(root).unwrap().count(), 2);
            task.abort();
            let _ = task.await;
        }
    });
}

#[test]
fn edit_watch_limits_incomplete_writes_and_reports_a_later_failure_again() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let root = temp_ssh_dir();
        std::fs::write(root.join("conf"), "old").unwrap();
        let failures = Arc::new(AtomicUsize::new(5));
        let mut fs = Fs::new(root.clone());
        fs.publish_fault = Some(PublishFault::DirectoryDenied);
        fs.fail_writes = Some(failures.clone());
        let (client, server) = tokio::io::duplex(65536);
        let task = tokio::spawn(russh_sftp::server::run(server, fs));
        let (send, receive) = crossbeam_channel::unbounded();
        let files = Files::new(SftpSession::new(client).await.unwrap(), send);
        files.handle(Request::Edit { id: 8, remote: "/conf".into(), dir: temp_ssh_dir() });
        let Reply::Editing { local, .. } = next_edit_reply(&receive).await else { panic!("expected editing") };
        std::fs::write(&local, "first edit").unwrap();
        let warning = next_edit_reply(&receive).await;
        assert!(matches!(&warning, Reply::SaveFailed { error, .. } if error.starts_with("The remote file may be incomplete: ")), "{warning:?}");
        assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"");
        tokio::time::timeout(Duration::from_secs(5), async {
            while failures.load(Ordering::SeqCst) > 1 { tokio::time::sleep(EDIT_POLL).await; }
        }).await.unwrap();
        tokio::time::sleep(EDIT_POLL * 4).await;
        assert_eq!(failures.load(Ordering::SeqCst), 1);
        assert!(receive.is_empty());
        std::fs::write(&local, "second edit").unwrap();
        assert_eq!(next_edit_reply(&receive).await, warning);
        assert!(matches!(next_edit_reply(&receive).await, Reply::Saved { id: 8, atomic: false, .. }));
        assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"second edit");
        failures.store(1, Ordering::SeqCst);
        std::fs::write(&local, "third edit").unwrap();
        assert_eq!(next_edit_reply(&receive).await, warning);
        assert!(matches!(next_edit_reply(&receive).await, Reply::Saved { id: 8, atomic: false, .. }));
        assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"third edit");
        files.handle(Request::Cancel { id: 8 });
        assert!(matches!(next_edit_reply(&receive).await, Reply::Failed { id: Some(8), .. }));
        task.abort();
        let _ = task.await;
    });
}

#[test]
fn device_names_and_control_characters_cannot_be_download_targets() {
    for name in ["NUL", "con.txt", "aux .dat", "COM1", "lpt².doc", "CONOUT$"] {
        assert_ne!(safe_name(name, true), name);
    }
    assert_eq!(safe_name("a\u{1b}b", true), "a_b");
    assert_eq!(local_name("context.txt"), "context.txt");
}

#[tokio::test]
async fn cancelled_upload_does_not_report_a_name_collision() {
    let dir = temp_ssh_dir();
    let local = dir.join("busy");
    std::fs::write(&local, b"file").unwrap();
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(dir.clone())));
    let files = Files::new(SftpSession::new(client).await.unwrap(), crossbeam_channel::unbounded().0);
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(matches!(files.upload(1, &local, "/", &cancel, Collision::Ask, false).await, Err(e) if e == "cancelled"));
    assert_eq!(std::fs::read(local).unwrap(), b"file");
    task.abort();
    let _ = task.await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn cancel_before_in_place_fallback_preserves_original() {
    let local = temp_ssh_dir().join("conf");
    std::fs::write(&local, b"uploaded").unwrap();
    for fault in [PublishFault::ForeignOwner, PublishFault::DirectoryDenied] {
        for direct in [false, true] {
            let root = temp_ssh_dir();
            std::fs::write(root.join("conf"), b"original").unwrap();
            let cancel = Arc::new(CancellationToken::new());
            let mut fs = Fs::new(root.clone());
            fs.publish_fault = Some(fault);
            fs.cancel_open = Some((direct, cancel.clone()));
            let (client, server) = tokio::io::duplex(65536);
            let task = tokio::spawn(russh_sftp::server::run(server, fs));
            let files = Files::new(SftpSession::new(client).await.unwrap(), crossbeam_channel::unbounded().0);
            let reply = files.upload(3, &local, "/", &cancel, Collision::Overwrite, false).await;
            let bytes = std::fs::read(root.join("conf")).unwrap();
            if direct {
                assert_eq!(bytes, b"uploaded");
                assert!(matches!(reply, Ok(Reply::Uploaded { .. })));
            } else {
                assert_eq!(bytes, b"original");
                assert_eq!(reply.unwrap_err(), "cancelled");
            }
            assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
            task.abort();
            let _ = task.await;
        }
    }
}

#[tokio::test]
async fn closing_owner_stops_recursive_changes_after_the_current_operation() {
    for remove in [true, false] {
        let root = temp_ssh_dir();
        std::fs::create_dir(root.join("tree")).unwrap();
        for name in ["a", "b"] { std::fs::write(root.join("tree").join(name), name).unwrap(); }
        let mut fs = Fs::new(root.clone());
        let (notify, paused) = tokio::sync::oneshot::channel();
        fs.first_change = Some(notify);
        let (client, server) = tokio::io::duplex(65536);
        let task = tokio::spawn(russh_sftp::server::run(server, fs));
        let (send, receive) = crossbeam_channel::unbounded();
        let files = Files::new(SftpSession::new(client).await.unwrap(), send);
        let peer = files.session.clone();
        let path = "/tree".into();
        files.handle(if remove { Request::Remove { path, dir: true } } else { Request::Chmod { path, mode: 0o700, recursive: true } });
        let resume = tokio::time::timeout(Duration::from_secs(5), paused).await.unwrap().unwrap();
        files.cancel_all();
        resume.send(()).unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(reply) = receive.try_recv() { break reply; }
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        assert!(matches!(reply, Reply::Failed { error, .. } if error.contains("cancelled after 1")));
        assert_eq!(peer.read_dir("/tree").await.unwrap().count(), if remove { 1 } else { 2 });
        task.abort();
        let _ = task.await;
    }
}

#[tokio::test]
async fn preview_capacity_stays_within_the_limit_and_does_not_block_mutations() {
    let root = temp_ssh_dir();
    let limit = 256 * 1024;
    std::fs::write(root.join("note"), vec![b'x'; limit]).unwrap();
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(root)));
    let (send, receive) = crossbeam_channel::unbounded();
    let files = Files::new(SftpSession::new(client).await.unwrap(), send);
    let reads = ReadClient::new(files.reads.clone());
    let view = || Request::View { remote: "/note".into(), preview: true, target: None };
    let first = reads.submit(1, view()).unwrap();
    files.dispatch_reads();
    let held = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Ok(value) = first.try_recv() { return value; }
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
    let Reply::Viewed { result: Ok(data), .. } = held.reply else { panic!() };
    assert_eq!(data.len(), limit);
    let second = reads.submit(2, view()).unwrap();
    files.dispatch_reads();
    files.handle(Request::Mkdir { path: "/dir".into() });
    assert!(matches!(next_edit_reply(&receive).await, Reply::Changed { .. }));
    assert!(second.is_empty());
    files.cancel_all();
    assert!(!held.lease.is_current());
    println!("preview_capacity={} limit={limit}", data.capacity());
    assert_eq!(data.capacity(), limit);
    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn repeated_reads_keep_only_the_last_list_and_preview() {
    let root = temp_ssh_dir();
    for path in ["old", "new"] { std::fs::write(root.join(path), vec![42; CHUNK]).unwrap(); }
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(root)));
    let (send, receive) = crossbeam_channel::unbounded();
    let files = Files::new(SftpSession::new(client).await.unwrap(), send);
    let runtime = tokio::runtime::Handle::current();
    let before = runtime.metrics().num_alive_tasks();
    for id in 0..32 { files.handle(Request::List { id, paths: vec!["/".into()] }); }
    for i in 0..32 {
        files.handle(Request::View { remote: if i == 31 { "/new" } else { "/old" }.into(), preview: true, target: None });
    }
    let tasks = runtime.metrics().num_alive_tasks() - before;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !files.running.lock().unwrap().active.is_empty() || receive.len() < 2 { tokio::task::yield_now().await; }
    }).await.unwrap();
    let replies: Vec<_> = receive.try_iter().collect();
    let bytes: usize = replies.iter().map(|reply| match reply {
        Reply::Viewed { result: Ok(data), .. } => data.len(),
        _ => 0,
    }).sum();
    println!("tasks={tasks} replies={} preview_bytes={bytes}", replies.len());
    assert_eq!((tasks, replies.len(), bytes), (2, 2, CHUNK));
    assert!(replies.iter().any(|r| matches!(r, Reply::Listing { id: 31, .. })));
    assert!(replies.iter().any(|r| matches!(r, Reply::Viewed { remote, .. } if remote == "/new")));
    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn bulk_upload_uses_one_dispatcher_and_cancels_waiting_jobs() {
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(temp_ssh_dir())));
    let (send, receive) = crossbeam_channel::unbounded();
    let files = Files::new(SftpSession::new(client).await.unwrap(), send);
    let runtime = tokio::runtime::Handle::current();
    let before = runtime.metrics().num_alive_tasks();
    for id in 0..4096 {
        files.handle(Request::Upload { id, local: "missing".into(), dir: "/".into(), choice: Collision::KeepBoth });
    }
    assert_eq!(runtime.metrics().num_alive_tasks() - before, 1);
    files.handle(Request::Cancel { id: 4095 });
    assert!(matches!(receive.try_recv(), Ok(Reply::Failed { id: Some(4095), .. })));
    files.cancel_all();
    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn occupied_transfer_slots_leave_navigation_and_cancellation_available() {
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(temp_ssh_dir())));
    let (send, receive) = crossbeam_channel::unbounded();
    let files = Files::new(SftpSession::new(client).await.unwrap(), send);
    let slots = files.slots.available_permits();
    assert_eq!(slots * std::mem::size_of::<[u8; CHUNK]>(), 524288);
    let held = files.slots.try_acquire_many(slots as u32).unwrap();
    files.handle(Request::Upload { id: 1, local: "missing".into(), dir: "/".into(), choice: Collision::KeepBoth });
    files.handle(Request::List { id: 2, paths: vec!["/".into()] });
    assert!(matches!(next_edit_reply(&receive).await, Reply::Listing { id: 2, .. }));
    files.handle(Request::Cancel { id: 1 });
    assert!(matches!(next_edit_reply(&receive).await, Reply::Failed { id: Some(1), error } if error == "cancelled"));
    drop(held);
    assert_eq!(files.slots.available_permits(), slots);
    task.abort();
    let _ = task.await;
}

thread_local! { pub(super) static WATCH_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[tokio::test]
async fn idle_edit_watch_limits_reads_and_finds_same_stamp_changes() {
    let path = temp_ssh_dir().join("watch");
    std::fs::write(&path, [1; CHUNK]).unwrap();
    let saved = edit_stamp(&path).await.unwrap().unwrap();
    WATCH_BYTES.with(|b| b.set(0));
    let mut watch = EditWatch::default();
    for _ in 0..60 {
        assert!(watch.poll(&path, Some(saved)).await.unwrap() == Some(saved));
    }
    let bytes = WATCH_BYTES.with(|b| b.get());
    assert_eq!(bytes, 4 * CHUNK);
    std::fs::write(&path, [2; CHUNK]).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(saved.modified.unwrap()).unwrap();
    let mut detected = false;
    for _ in 0..15 {
        if watch.poll(&path, Some(saved)).await.unwrap() != Some(saved) { detected = true; break; }
    }
    assert!(detected);
    std::fs::write(&path, b"new").unwrap();
    assert_eq!(watch.poll(&path, Some(saved)).await.unwrap().unwrap().size, 3);
    std::fs::remove_file(&path).unwrap();
    assert!(watch.poll(&path, Some(saved)).await.unwrap().is_none());
}

#[test]
fn listing_sort_preserves_groups_case_ties_and_links() {
    let mut entries: Vec<_> = (0..512).map(|i| Entry {
        name: format!("{}{}", ["Я", "я", "A", "a"][i % 4], i * 7 % 13),
        dir: i % 3 == 0, link: i % 5 == 0, size: i as u64, modified: None, mode: None,
    }).collect();
    let mut expected = entries.clone();
    expected.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then_with(|| a.name.cmp(&b.name)));
    sort(&mut entries);
    assert_eq!(entries, expected);
    sort(&mut entries);
    assert_eq!(entries, expected);
    sort(&mut []);
}

#[tokio::test]
async fn cancelled_temp_write_stays_cancelled_for_edit_owner() {
    let root = temp_ssh_dir();
    std::fs::write(root.join("conf"), b"original").unwrap();
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(root.clone())));
    let session = SftpSession::new(client).await.unwrap();
    let cancel = CancellationToken::new();
    let error = crate::sftp_publish::publish(&session, "/conf", &cancel, async |_| {
        cancel.cancel();
        std::future::pending().await
    }).await.unwrap_err();
    assert_eq!(error.message, "cancelled");
    assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"original");
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
    assert!(cancel.is_cancelled());
    task.abort();
    let _ = task.await;
}

#[derive(Default)]
pub(super) struct Gates {
    pub sorting: Option<Sender<std::thread::ThreadId>>,
    pub(super) commit: Option<(Notify, Notify)>,
    pub(super) poll: Option<(Notify, Notify)>,
    pub(super) saving: Notify,
    pub(super) checked: Notify,
    pub(super) waiting: Notify,
    pub(super) copies: Option<(Sender<usize>, Arc<Semaphore>)>,
}

#[tokio::test]
async fn cancel_queued_download_commit_preserves_original() {
    for close in [false, true] {
        let root = temp_ssh_dir();
        let dir = temp_ssh_dir();
        std::fs::write(root.join("conf"), b"replacement").unwrap();
        std::fs::write(dir.join("conf"), b"original").unwrap();
        let (client, server) = tokio::io::duplex(65536);
        let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(root)));
        let (send, receive) = crossbeam_channel::unbounded();
        let mut files = Files::new(SftpSession::new(client).await.unwrap(), send);
        Arc::get_mut(&mut files.gates).unwrap().commit = Some(Default::default());
        let (ready, resume) = files.gates.commit.as_ref().unwrap();
        files.handle(Request::Download { id: 33, remote: "/conf".into(), dir: dir.clone(), choice: Collision::Overwrite });
        tokio::time::timeout(Duration::from_secs(5), ready.notified()).await.unwrap();
        if close { files.cancel_all(); } else { files.handle(Request::Cancel { id: 33 }); }
        resume.notify_one();
        let reply = next_edit_reply(&receive).await;
        assert_eq!(std::fs::read(dir.join("conf")).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
        assert_eq!(reply, Reply::Failed { id: Some(33), error: "cancelled".into() });
        assert!(receive.is_empty());
        task.abort();
        let _ = task.await;
    }
}

#[tokio::test]
async fn edit_revalidates_after_waiting_for_slot() {
    for fault in [None, Some(PublishFault::DirectoryDenied)] {
        let root = temp_ssh_dir();
        std::fs::write(root.join("conf"), b"original").unwrap();
        let mut fs = Fs::new(root.clone());
        fs.publish_fault = fault;
        let (client, server) = tokio::io::duplex(65536);
        let task = tokio::spawn(russh_sftp::server::run(server, fs));
        let (send, receive) = crossbeam_channel::unbounded();
        let files = Files::new(SftpSession::new(client).await.unwrap(), send);
        files.handle(Request::Edit { id: 8, remote: "/conf".into(), dir: temp_ssh_dir() });
        let Reply::Editing { local, .. } = next_edit_reply(&receive).await else { panic!() };
        let held = files.slots.try_acquire_many(8).unwrap();
        std::fs::write(&local, b"version A").unwrap();
        tokio::time::timeout(Duration::from_secs(5), files.gates.saving.notified()).await.unwrap();
        std::fs::write(&local, b"").unwrap();
        drop(held);
        tokio::time::timeout(Duration::from_secs(5), files.gates.checked.notified()).await.unwrap();
        assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"original");
        assert!(receive.is_empty());
        std::fs::write(&local, b"final B").unwrap();
        assert!(matches!(next_edit_reply(&receive).await, Reply::Saved { id: 8, .. }));
        assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"final B");
        assert_eq!(std::fs::read_dir(local.parent().unwrap()).unwrap().count(), 1);
        files.handle(Request::Cancel { id: 8 });
        assert!(matches!(next_edit_reply(&receive).await, Reply::Failed { id: Some(8), .. }));
        task.abort();
        let _ = task.await;
    }
}

#[tokio::test]
async fn unknown_size_download_shows_bytes_before_eof() {
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(temp_ssh_dir())));
    let (send, receive) = crossbeam_channel::unbounded();
    let files = Files::new(SftpSession::new(client).await.unwrap(), send);
    let (mut writer, mut reader) = tokio::io::duplex(1024);
    let mut target = tokio::io::sink();
    let copy = files.copy(17, &mut reader, &mut target, None);
    tokio::pin!(copy);
    writer.write_all(b"first").await.unwrap();
    tokio::select! {
        biased;
        _ = &mut copy => panic!(),
        _ = std::future::ready(()) => {}
    }
    assert_eq!(receive.try_recv(), Ok(Reply::Progress { id: 17, done: 5, total: 0 }));
    writer.write_all(b"more").await.unwrap();
    drop(writer);
    copy.await.unwrap();
    assert_eq!(receive.try_iter().last(), Some(Reply::Progress { id: 17, done: 9, total: 9 }));
    let (mut writer, mut reader) = tokio::io::duplex(1024);
    writer.write_all(b"first").await.unwrap();
    let cancel = CancellationToken::new();
    let mut target = tokio::io::sink();
    let copy = until_cancelled(&cancel, files.copy(18, &mut reader, &mut target, None));
    tokio::pin!(copy);
    tokio::select! {
        biased;
        _ = &mut copy => panic!(),
        _ = std::future::ready(()) => {}
    }
    cancel.cancel();
    assert_eq!(copy.await.unwrap_err(), "cancelled");
    assert_eq!(receive.try_iter().collect::<Vec<_>>(), [Reply::Progress { id: 18, done: 5, total: 0 }]);
    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn reverse_cancellation_and_queue_budgets() {
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(temp_ssh_dir())));
    let (send, receive) = crossbeam_channel::unbounded();
    let files = Files::new(SftpSession::new(client).await.unwrap(), send);
    let held = files.slots.try_acquire_many(8).unwrap();
    let queue = |id, size| files.handle(Request::PasteImage { id, local: "x".repeat(size).into() });
    for id in 0..4096 { queue(id, 1); }
    for id in (0..4096).rev() {
        files.handle(Request::Cancel { id });
        assert_eq!(receive.try_recv(), Ok(Reply::Failed { id: Some(id), error: "cancelled".into() }));
    }
    assert_eq!(files.running.lock().unwrap().active.capacity(), 0);
    for id in 0..4096 { queue(id, 1); }
    queue(4096, 1);
    assert!(matches!(receive.try_recv(), Ok(Reply::Failed { id: Some(4096), .. })));
    for id in 0..4096 { files.handle(Request::Cancel { id }); }
    assert_eq!(receive.try_iter().count(), 4096);
    for _ in 0..2 {
        for id in 0..32 { queue(id, 1024 * 1024); }
        queue(32, 1);
        assert!(matches!(receive.try_recv(), Ok(Reply::Failed { id: Some(32), .. })));
        files.handle(Request::Cancel { id: 2 });
        queue(2, 1);
        assert_eq!(receive.try_iter().count(), 1);
        for id in 0..32 { files.handle(Request::Cancel { id }); }
        assert_eq!(receive.try_iter().count(), 32);
        assert_eq!(files.running.lock().unwrap().bytes, 0);
    }
    for id in [5, 1, 7] { queue(id, 1); }
    files.handle(Request::Cancel { id: 1 });
    queue(1, 1);
    {
        let mut jobs = files.running.lock().unwrap();
        for id in [5, 7, 1] {
            let (job, _, _) = jobs.take_next().unwrap();
            assert!(job == Job::Transfer(id));
            jobs.forget(job, &files.reads);
        }
        assert_eq!(jobs.bytes, 0);
    }
    drop(held);
    task.abort();
    let _ = task.await;
}

tokio::task_local! { pub(super) static BLOCK_READ: Arc<Notify>; }

#[tokio::test]
async fn edit_watch_cancel_interrupts_hash() {
    let path = temp_ssh_dir().join("edit");
    std::fs::write(&path, vec![1; CHUNK * 2]).unwrap();
    let cancel = CancellationToken::new();
    let ready = Arc::new(Notify::new());
    WATCH_BYTES.with(|b| b.set(0));
    let hash = BLOCK_READ.scope(ready.clone(), until_cancelled(&cancel, edit_stamp(&path)));
    let interrupt = async { ready.notified().await; cancel.cancel(); };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(hash, interrupt) }).await.unwrap();
    assert!(matches!(result, Err(error) if error == "cancelled"));
    assert_eq!(WATCH_BYTES.with(|b| b.get()), CHUNK);
}

#[tokio::test]
async fn rejected_edit_limits_reads_until_next_change() {
    let root = temp_ssh_dir();
    std::fs::write(root.join("conf"), b"original").unwrap();
    let mut fs = Fs::new(root);
    fs.publish_fault = Some(PublishFault::ReadOnly);
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, fs));
    let (send, receive) = crossbeam_channel::unbounded();
    let mut files = Files::new(SftpSession::new(client).await.unwrap(), send);
    Arc::get_mut(&mut files.gates).unwrap().poll = Some(Default::default());
    let (ready, tick) = files.gates.poll.as_ref().unwrap();
    let wait = || tokio::time::timeout(Duration::from_secs(5), ready.notified());
    files.handle(Request::Edit { id: 8, remote: "/conf".into(), dir: temp_ssh_dir() });
    let Reply::Editing { local, .. } = next_edit_reply(&receive).await else { panic!() };
    wait().await.unwrap();
    std::fs::write(&local, vec![1; CHUNK]).unwrap();
    let modified = std::fs::metadata(&local).unwrap().modified().unwrap();
    tick.notify_one();
    assert!(matches!(next_edit_reply(&receive).await, Reply::SaveFailed { id: 8, .. }));
    wait().await.unwrap();
    WATCH_BYTES.with(|b| b.set(0));
    for _ in 0..60 {
        tick.notify_one();
        wait().await.unwrap();
    }
    assert_eq!(WATCH_BYTES.with(|b| b.get()), 4 * CHUNK);
    assert!(receive.is_empty());
    std::fs::write(&local, vec![2; CHUNK]).unwrap();
    std::fs::File::options().write(true).open(&local).unwrap().set_modified(modified).unwrap();
    for _ in 0..15 {
        tick.notify_one();
        wait().await.unwrap();
        if !receive.is_empty() { break; }
    }
    assert!(matches!(receive.try_recv(), Ok(Reply::SaveFailed { id: 8, .. })));
    files.handle(Request::Cancel { id: 8 });
    assert!(matches!(next_edit_reply(&receive).await, Reply::Failed { id: Some(8), .. }));
    task.abort();
    let _ = task.await;
}

impl Files {
    pub(crate) fn hold_copies(&mut self, ready: Sender<usize>, resume: Arc<Semaphore>) -> Arc<Semaphore> {
        Arc::get_mut(&mut self.gates).unwrap().copies = Some((ready, resume));
        self.slots.clone()
    }
}

#[tokio::test]
async fn waiting_for_a_slot_keeps_the_head_in_the_budget() {
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(temp_ssh_dir())));
    let (send, receive) = crossbeam_channel::unbounded();
    let files = Files::new(SftpSession::new(client).await.unwrap(), send);
    let held = files.slots.try_acquire_many(8).unwrap();
    let queue = |id, size| files.handle(Request::PasteImage { id, local: "x".repeat(size).into() });
    queue(0, MAX_PATH_BYTES);
    files.gates.waiting.notified().await;
    queue(1, 1);
    assert!(matches!(receive.try_recv(), Ok(Reply::Failed { id: Some(1), .. })));
    files.handle(Request::Cancel { id: 0 });
    assert!(matches!(next_edit_reply(&receive).await, Reply::Failed { id: Some(0), .. }));
    queue(0, 1);
    files.gates.waiting.notified().await;
    assert_eq!(files.running.lock().unwrap().bytes, 1);
    files.cancel_all();
    assert!(matches!(next_edit_reply(&receive).await, Reply::Failed { id: Some(0), .. }));
    assert_eq!(files.running.lock().unwrap().bytes, 0);
    drop(held);
    task.abort();
    let _ = task.await;
}

#[test]
fn pending_open_releases_paths_and_keeps_reply_order() {
    let (send, receive) = crossbeam_channel::unbounded();
    let mut pending = Pending::new(send);
    let request = |id| Request::PasteImage { id, local: "x".into() };
    for id in 0..4096 { pending.push(request(id)); }
    for id in (0..4096).rev() {
        pending.push(Request::Cancel { id });
        assert_eq!(receive.try_recv(), Ok(Reply::Failed { id: Some(id), error: "cancelled".into() }));
    }
    assert!(pending.items.is_empty());
    assert_eq!(pending.bytes, 0);
    pending.push(Request::PasteImage { id: 8, local: "x".repeat(MAX_PATH_BYTES).into() });
    pending.push(request(9));
    assert!(matches!(receive.try_recv(), Ok(Reply::Failed { id: Some(9), .. })));
    pending.push(Request::Cancel { id: 8 });
    assert!(matches!(receive.try_recv(), Ok(Reply::Failed { id: Some(8), .. })));
    for id in [4, 9, 3] { pending.push(request(id)); }
    pending.push(Request::Cancel { id: 9 });
    pending.push(request(9));
    pending.fail("closed");
    assert_eq!(receive.try_iter().map(|event| match event {
        Reply::Failed { id: Some(id), .. } => id,
        _ => panic!(),
    }).collect::<Vec<_>>(), [9, 4, 3, 9]);
}

#[tokio::test]
async fn copy_short_source_preserves_target() {
    let root = temp_ssh_dir();
    let dir = temp_ssh_dir();
    let bytes = vec![42; 65536];
    std::fs::write(root.join("conf"), &bytes).unwrap();
    std::fs::write(dir.join("conf"), b"original").unwrap();
    let mut fs = Fs::new(root.clone());
    fs.publish_fault = Some(PublishFault::ShortSource);
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, fs));
    let (send, receive) = crossbeam_channel::unbounded();
    let files = Files::new(SftpSession::new(client).await.unwrap(), send);
    let cancel = Arc::new(CancellationToken::new());
    let result = files.download(1, "/conf", &dir, &cancel, Collision::Overwrite).await;
    assert!(result.is_err());
    assert_eq!(std::fs::read(dir.join("conf")).unwrap(), b"original");
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
    for expected in [131072, 1] {
        let result = crate::sftp_publish::publish(&files.session, "/conf", &cancel, async |target| {
            files.copy(2, &mut &bytes[..], target, Some(expected)).await
        }).await;
        assert_eq!(result.unwrap_err().risk, SaveRisk::Unchanged);
        assert_eq!(std::fs::read(root.join("conf")).unwrap(), bytes);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    }
    assert!(receive.try_iter().all(|reply| !matches!(reply, Reply::Progress { done, total, .. } if done == total)));
    task.abort();
}

#[tokio::test]
async fn compensating_size_changes_roll_back_the_tree() {
    let root = temp_ssh_dir();
    let dir = temp_ssh_dir();
    std::fs::create_dir(root.join("tree")).unwrap();
    for file in ["a", "b"] { std::fs::write(root.join("tree").join(file), [1, 2]).unwrap(); }
    let mut fs = Fs::new(root);
    fs.publish_fault = Some(PublishFault::ShortSource);
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, fs));
    let session = SftpSession::new(client).await.unwrap();
    let result = crate::sftp_tree::download(&session, "/tree", &dir, &mut |_, _| {}).await;
    assert!(result.unwrap_err().contains("during transfer"));
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 0);
    task.abort();
}

#[tokio::test]
async fn shared_conn_rejects_second_writer() {
    for fault in [None, Some(PublishFault::DirectoryDenied)] {
        let root = temp_ssh_dir();
        let local = temp_ssh_dir().join("conf");
        std::fs::write(&local, b"new").unwrap();
        std::fs::write(root.join("conf"), b"original").unwrap();
        let shared = transfer_slots();
        let open = || async {
            let (client, server) = tokio::io::duplex(65536);
            let mut fs = Fs::new(root.clone());
            fs.publish_fault = fault;
            tokio::spawn(russh_sftp::server::run(server, fs));
            Files::with_slots(SftpSession::new(client).await.unwrap(), crossbeam_channel::unbounded().0, shared.clone())
        };
        let mut first = open().await;
        let second = open().await;
        let (ready, paused) = crossbeam_channel::bounded(1);
        let resume = Arc::new(Semaphore::new(0));
        first.hold_copies(ready, resume.clone());
        let cancel = CancellationToken::new();
        let writing = first.upload(1, &local, "/", &cancel, Collision::Overwrite, false);
        tokio::pin!(writing);
        tokio::select! {
            result = &mut writing => panic!("{result:?}"),
            _ = async { while paused.try_recv().is_err() { tokio::task::yield_now().await; } } => {}
        }
        let busy = second.upload(2, &local, "/./", &cancel, Collision::Overwrite, false).await.unwrap();
        assert!(matches!(busy, Reply::UploadCollision { replaceable: false, .. }));
        assert!(second.reserve_write("/other").is_some());
        resume.add_permits(1);
        assert!(matches!(writing.await, Ok(Reply::Uploaded { .. })));
        assert!(second.reserve_write("/conf").is_some());
        assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"new");
    }
}

#[tokio::test]
async fn changed_destination_rejects_publication() {
    let root = temp_ssh_dir();
    let dest = root.join("conf");
    std::fs::write(&dest, b"original").unwrap();
    let (client, server) = tokio::io::duplex(65536);
    tokio::spawn(russh_sftp::server::run(server, Fs::new(root.clone())));
    let session = SftpSession::new(client).await.unwrap();
    let result = crate::sftp_publish::publish(&session, "/conf", &CancellationToken::new(), async |file| {
        file.write_all(b"new").await.unwrap();
        std::fs::write(&dest, b"external edit").unwrap();
        Ok(())
    }).await;
    assert!(result.unwrap_err().message.contains("target changed"));
    assert_eq!(std::fs::read(&dest).unwrap(), b"external edit");
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
}

#[tokio::test]
async fn cancel_after_editing_queued_removes_unclaimed_copy() {
    let root = temp_ssh_dir();
    std::fs::write(root.join("conf"), b"original").unwrap();
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(root)));
    let (send, receive) = crossbeam_channel::unbounded();
    let files = Files::new(SftpSession::new(client).await.unwrap(), send);
    let reads = ReadClient::new(files.reads.clone());
    reads.require_edit_claims();
    for accept in [false, true] {
        let dir = temp_ssh_dir();
        files.handle(Request::Edit { id: 8, remote: "/conf".into(), dir: dir.clone() });
        let Reply::Editing { local, .. } = next_edit_reply(&receive).await else { panic!() };
        assert!(local.exists());
        if accept {
            assert!(!reads.claim_edit(8, &dir));
            assert!(reads.claim_edit(8, &local));
            std::fs::write(&local, b"private change").unwrap();
        }
        files.handle(Request::Cancel { id: 8 });
        assert!(!reads.claim_edit(8, &local));
        assert!(matches!(next_edit_reply(&receive).await, Reply::Failed { id: Some(8), .. }));
        assert!(!reads.claim_edit(8, &local));
        if accept {
            assert_eq!(std::fs::read(local).unwrap(), b"private change");
        } else {
            assert!(!local.exists() && !dir.join("8").exists());
        }
    }
    drop(receive);
    let dir = temp_ssh_dir();
    let cancel = Arc::new(CancellationToken::new());
    let result = tokio::time::timeout(Duration::from_secs(3), files.edit(9, "/conf", &dir, &cancel, None)).await.unwrap();
    assert!(result.is_err());
    assert!(!dir.join("9").exists());
    task.abort();
}

#[tokio::test]
async fn two_listings_do_not_sort_on_the_ssh_worker() {
    let root = temp_ssh_dir();
    for i in 0..64 { std::fs::write(root.join(format!("item-{i}")), b"x").unwrap(); }
    let (client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(russh_sftp::server::run(server, Fs::new(root)));
    let mut files = Files::new(SftpSession::new(client).await.unwrap(), crossbeam_channel::unbounded().0);
    let (observed, threads) = crossbeam_channel::unbounded();
    Arc::get_mut(&mut files.gates).unwrap().sorting = Some(observed);
    let cancel = Arc::new(CancellationToken::new());
    let (a, b) = tokio::join!(files.listing(1, "/", &cancel), files.listing(2, "/", &cancel));
    for reply in [a, b] {
        assert!(matches!(reply, Ok(Reply::Listing { entries, .. }) if entries.len() == 64));
    }
    let ids = threads.try_iter().collect::<Vec<_>>();
    let on_worker = ids.iter().filter(|id| **id == std::thread::current().id()).count();
    println!("inline_sorts={on_worker} total={}", ids.len());
    assert_eq!(ids.len(), 2);
    assert_eq!(on_worker, 0);
    task.abort();
}

async fn channel_files(fs: Fs, shared: Transfers) -> (Files, crossbeam_channel::Receiver<Reply>) {
    let (client, server) = tokio::io::duplex(65536);
    tokio::spawn(russh_sftp::server::run(server, fs));
    let (tx, rx) = crossbeam_channel::unbounded();
    (Files::with_slots(SftpSession::new(client).await.unwrap(), tx, shared), rx)
}

#[tokio::test]
async fn tree_rollback_cannot_remove_another_channels_confirmed_write() {
    let root = temp_ssh_dir();
    let tree = temp_ssh_dir().join("tree");
    std::fs::create_dir(&tree).unwrap();
    std::fs::write(tree.join("a"), b"a").unwrap();
    std::fs::write(tree.join("b"), b"b").unwrap();
    let mut fs = Fs::new(root.clone());
    let (start, ready) = tokio::sync::oneshot::channel();
    fs.first_change = Some(start);
    fs.gate_open = Some("close".into());
    let shared = transfer_slots();
    let (first, _) = channel_files(fs, shared.clone()).await;
    let (second, _) = channel_files(Fs::new(root.clone()), shared).await;
    let cancel = Arc::new(CancellationToken::new());
    let stop = cancel.clone();
    let task = tokio::spawn(async move { first.upload(1, &tree, "/", &stop, Collision::Overwrite, false).await });
    let resume = ready.await.unwrap();
    let local = temp_ssh_dir().join("a");
    std::fs::write(&local, b"other").unwrap();
    for choice in [Collision::Overwrite, Collision::KeepBoth] {
        let reply = second.upload(2, &local, "/tree", &CancellationToken::new(), choice, false).await.unwrap();
        assert!(matches!(reply, Reply::UploadCollision { replaceable: false, .. }));
    }
    assert!(second.reserve_write("/tree2/a").is_some());
    assert!(second.reserve_write("/tree/./sub/../a").is_none());
    cancel.cancel();
    resume.send(()).unwrap();
    assert!(task.await.unwrap().is_err());
    assert!(!root.join("tree").exists());
    assert!(second.reserve_write("/tree/a").is_some());
}

#[tokio::test]
async fn direct_overwrite_rejects_changed_source_before_truncate() {
    for changed in [b"grow".as_slice(), b"s"] {
        let root = temp_ssh_dir();
        let local = temp_ssh_dir().join("conf");
        std::fs::write(&local, b"ok").unwrap();
        std::fs::write(root.join("conf"), b"original").unwrap();
        std::fs::hard_link(root.join("conf"), root.join("alias")).unwrap();
        let mut fs = Fs::new(root.clone());
        fs.publish_fault = Some(PublishFault::DirectoryDenied);
        let (start, ready) = tokio::sync::oneshot::channel();
        fs.first_change = Some(start);
        fs.gate_open = Some("/conf".into());
        let (files, _) = channel_files(fs, transfer_slots()).await;
        let change = async {
            let resume = ready.await.unwrap();
            std::fs::write(&local, changed).unwrap();
            resume.send(()).unwrap();
        };
        let cancel = CancellationToken::new();
        let (_, result) = tokio::join!(change, files.upload(1, &local, "/", &cancel, Collision::Overwrite, false));
        assert!(result.is_err());
        for path in ["conf", "alias"] { assert_eq!(std::fs::read(root.join(path)).unwrap(), b"original"); }
        assert_eq!(std::fs::read_dir(local.parent().unwrap()).unwrap().count(), 1);
    }
}

#[tokio::test]
async fn backup_rechecks_permissions_before_rename() {
    let root = temp_ssh_dir();
    std::fs::write(root.join("conf"), b"old").unwrap();
    let mut fs = Fs::new(root.clone());
    fs.publish_fault = Some(PublishFault::ModeChanged);
    let (files, _) = channel_files(fs, transfer_slots()).await;
    let result = crate::sftp_publish::publish(&files.session, "/conf", &CancellationToken::new(), async |file| file.write_all(b"new").await.map_err(|e| e.to_string())).await;
    assert!(result.is_err());
    assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"old");
}

#[tokio::test]
async fn growth_after_exact_chunk_never_reports_complete_progress() {
    let (files, replies) = channel_files(Fs::new(temp_ssh_dir()), transfer_slots()).await;
    for len in [CHUNK+1, CHUNK] {
        let data = vec![1; len];
        let result = files.copy(2, &mut data.as_slice(), &mut tokio::io::sink(), Some(CHUNK as u64)).await;
        assert_eq!(result.is_ok(), len == CHUNK);
        assert_eq!(replies.try_iter().filter(|r| matches!(r, Reply::Progress { done, total, .. } if done == total)).count(), usize::from(len == CHUNK));
    }
}

#[tokio::test]
async fn busy_retry_does_not_replace_another_channels_save() {
    let root = temp_ssh_dir();
    std::fs::write(root.join("conf"), b"old").unwrap();
    let shared = transfer_slots();
    let (mut writer, _) = channel_files(Fs::new(root.clone()), shared.clone()).await;
    let (editor, replies) = channel_files(Fs::new(root.clone()), shared).await;
    editor.handle(Request::Edit { id: 8, remote: "/conf".into(), dir: temp_ssh_dir() });
    let Reply::Editing { local, .. } = next_edit_reply(&replies).await else { panic!() };
    let other = temp_ssh_dir().join("conf");
    std::fs::write(&other, b"new").unwrap();
    let (ready, paused) = crossbeam_channel::bounded(1);
    let resume = Arc::new(Semaphore::new(0));
    writer.hold_copies(ready, resume.clone());
    let task = tokio::spawn(async move { writer.upload(3, &other, "/", &CancellationToken::new(), Collision::Overwrite, false).await });
    while paused.try_recv().is_err() { tokio::task::yield_now().await; }
    std::fs::write(&local, b"local").unwrap();
    assert!(matches!(next_edit_reply(&replies).await, Reply::SaveFailed { error, .. } if error.contains("upload in progress")));
    resume.add_permits(1);
    task.await.unwrap().unwrap();
    assert!(matches!(next_edit_reply(&replies).await, Reply::SaveFailed { error, .. } if error.contains("target changed")));
    assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"new");
    editor.cancel_all();
}

#[tokio::test]
async fn lost_edit_consumer_releases_queued_copy_while_session_stays_open() {
    let root = temp_ssh_dir();
    std::fs::write(root.join("conf"), b"original").unwrap();
    let (files, replies) = channel_files(Fs::new(root), transfer_slots()).await;
    let reads = ReadClient::new(files.reads.clone());
    reads.require_edit_claims();
    let owner = reads.clone();
    files.handle(Request::Edit { id: 8, remote: "/conf".into(), dir: temp_ssh_dir() });
    let Reply::Editing { local, .. } = next_edit_reply(&replies).await else { panic!() };
    drop(replies);
    drop(reads);
    assert!(local.exists());
    drop(owner);
    tokio::time::timeout(Duration::from_secs(2), async {
        while !files.running.lock().unwrap().active.is_empty() { tokio::task::yield_now().await; }
    }).await.unwrap();
    assert!(!local.exists());
}

#[tokio::test]
async fn cancel_before_edit_download_commit_removes_job_directory() {
    for existing in [false, true] {
        let root = temp_ssh_dir();
        std::fs::write(root.join("conf"), b"original").unwrap();
        let dir = temp_ssh_dir();
        if existing { std::fs::create_dir(dir.join("8")).unwrap(); }
        let (mut files, replies) = channel_files(Fs::new(root), transfer_slots()).await;
        Arc::get_mut(&mut files.gates).unwrap().commit = Some(Default::default());
        let (ready, resume) = files.gates.commit.as_ref().unwrap();
        files.handle(Request::Edit { id: 8, remote: "/conf".into(), dir: dir.clone() });
        ready.notified().await;
        files.cancel_all();
        resume.notify_one();
        assert!(matches!(next_edit_reply(&replies).await, Reply::Failed { .. }));
        assert_eq!(dir.join("8").exists(), existing);
    }
}

#[tokio::test]
async fn edit_short_source_removes_job_directory() {
    let root = temp_ssh_dir();
    std::fs::write(root.join("conf"), b"short").unwrap();
    let mut fs = Fs::new(root);
    fs.publish_fault = Some(PublishFault::ShortSource);
    let (files, replies) = channel_files(fs, transfer_slots()).await;
    let dir = temp_ssh_dir();
    files.handle(Request::Edit { id: 8, remote: "/conf".into(), dir: dir.clone() });
    assert!(matches!(next_edit_reply(&replies).await, Reply::Failed { .. }));
    assert!(!dir.join("8").exists());
}

#[tokio::test]
async fn listing_ignores_saturated_local_file_slots() {
    let root = temp_ssh_dir();
    let (files, _) = channel_files(Fs::new(root), transfer_slots()).await;
    let occupied = Arc::new(Semaphore::new(0));
    let cancel = Arc::new(CancellationToken::new());
    let result = crate::file_work::TEST_SLOTS.scope(occupied, tokio::time::timeout(Duration::from_secs(2), files.listing(8, "/", &cancel))).await;
    println!("ready_before_release={}", usize::from(result.is_ok()));
    assert!(matches!(result, Ok(Ok(Reply::Listing { .. }))));
}

#[tokio::test]
async fn closing_or_rejecting_edit_revokes_before_next_poll() {
    for close in [false, true] {
        let root = temp_ssh_dir();
        std::fs::write(root.join("conf"), b"original").unwrap();
        let (files, replies) = channel_files(Fs::new(root), transfer_slots()).await;
        let reads = ReadClient::new(files.reads.clone());
        reads.require_edit_claims();
        let dir = temp_ssh_dir();
        files.handle(Request::Edit { id: 8, remote: "/conf".into(), dir: dir.clone() });
        let Reply::Editing { local, .. } = next_edit_reply(&replies).await else { panic!() };
        if close {
            files.cancel_all();
        } else {
            assert!(!reads.reject_edit(8, &dir));
            assert!(reads.reject_edit(8, &local));
        }
        assert!(!reads.claim_edit(8, &local));
        assert!(matches!(next_edit_reply(&replies).await, Reply::Failed { id: Some(8), .. }));
        assert!(!dir.join("8").exists());
    }
}

#[tokio::test]
async fn edit_refuses_external_change_since_download() {
    for deleted in [false, true] {
        let root = temp_ssh_dir();
        let path = root.join("conf");
        std::fs::write(&path, b"old").unwrap();
        let (editor, replies) = channel_files(Fs::new(root.clone()), transfer_slots()).await;
        let (other, _) = channel_files(Fs::new(root), transfer_slots()).await;
        editor.handle(Request::Edit { id: 8, remote: "/conf".into(), dir: temp_ssh_dir() });
        let Reply::Editing { local, .. } = next_edit_reply(&replies).await else { panic!() };
        if deleted {
            other.session.remove_file("/conf").await.unwrap();
        } else {
            let time = std::fs::metadata(&path).unwrap().modified().unwrap();
            other.session.write("/conf", b"new").await.unwrap();
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        }
        std::fs::write(&local, b"my edit").unwrap();
        assert!(matches!(next_edit_reply(&replies).await, Reply::SaveFailed { error, .. } if error.contains("target changed")));
        assert_eq!(std::fs::read(&local).unwrap(), b"my edit");
        if deleted { assert!(!path.exists()); } else { assert_eq!(std::fs::read(&path).unwrap(), b"new"); }
        editor.cancel_all();
    }
}

async fn lost_publication(fault: PublishFault, expected: &[u8]) {
    let root = temp_ssh_dir();
    std::fs::write(root.join("conf"), b"original").unwrap();
    let mut fs = Fs::new(root.clone());
    fs.publish_fault = Some(fault);
    let (files, _) = channel_files(fs, transfer_slots()).await;
    let revision = files.writing.watch("/conf");
    let path = temp_ssh_dir().join("conf");
    std::fs::write(&path, b"saved").unwrap();
    let error = files.put(tokio::fs::File::open(&path).await.unwrap(), "/conf", &CancellationToken::new()).await.unwrap_err();
    assert_eq!(error.risk, SaveRisk::Indeterminate);
    assert!(!revision.current());
    assert_eq!(std::fs::read(root.join("conf")).unwrap(), expected);
    assert!(!root.join("unexpected-retry").exists());
    assert_eq!(std::fs::read(&path).unwrap(), b"saved");
}

#[tokio::test]
async fn lost_open_reply_preserves_in_place_target() {
    lost_publication(PublishFault::LostOpen, b"original").await;
    lost_publication(PublishFault::LostTruncate, b"").await;
}

#[tokio::test]
async fn lost_rename_reply_requires_reconciliation() {
    lost_publication(PublishFault::LostRename, b"saved").await;
    lost_publication(PublishFault::LostInstall, b"saved").await;
}

async fn publish_new(fault: PublishFault) -> (std::path::PathBuf, Result<bool, crate::sftp_publish::SaveError>) {
    let root = temp_ssh_dir();
    std::fs::write(root.join("conf"), b"old").unwrap();
    let mut fs = Fs::new(root.clone());
    fs.publish_fault = Some(fault);
    let (files, _) = channel_files(fs, transfer_slots()).await;
    let result = crate::sftp_publish::publish(&files.session, "/conf", &CancellationToken::new(), async |file| file.write_all(b"new").await.map_err(|e| e.to_string())).await;
    (root, result)
}

#[tokio::test]
async fn an_unanswered_replacement_keeps_the_uploaded_copy() {
    let (root, result) = publish_new(PublishFault::Unanswered).await;
    assert_eq!(result.unwrap_err().risk, SaveRisk::Indeterminate);
    assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"old");
    let copy = std::fs::read_dir(&root).unwrap().flatten().map(|entry| entry.path()).find(|path| path.file_name().unwrap().to_string_lossy().contains(".aster-upload-")).unwrap();
    assert_eq!(std::fs::read(copy).unwrap(), b"new");
}

#[tokio::test]
async fn a_file_changed_before_the_backup_is_not_replaced() {
    let (root, result) = publish_new(PublishFault::Replaced).await;
    let error = result.unwrap_err();
    assert_eq!(error.risk, SaveRisk::Unchanged);
    assert!(error.message.contains("target changed during upload"), "{}", error.message);
    assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"changed elsewhere");
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
}

#[tokio::test]
async fn a_replaced_file_keeps_its_special_mode_bits() {
    let (root, result) = publish_new(PublishFault::SpecialMode).await;
    assert!(!result.unwrap());
    assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"new");
}

#[tokio::test]
async fn partial_tree_removal_invalidates_open_edit() {
    let root = temp_ssh_dir();
    let shared = transfer_slots();
    let (editor, _) = channel_files(Fs::new(root.clone()), shared.clone()).await;
    let mut fs = Fs::new(root.clone());
    let (notify, paused) = tokio::sync::oneshot::channel();
    fs.first_change = Some(notify);
    let (writer, replies) = channel_files(fs, shared).await;
    let revision = editor.writing.watch("/tree/a");
    let remove = || Request::Remove { path: "/tree".into(), dir: true };
    writer.handle(remove());
    assert!(matches!(next_edit_reply(&replies).await, Reply::Failed { .. }));
    assert!(revision.current());
    std::fs::create_dir(root.join("tree")).unwrap();
    std::fs::write(root.join("tree/a"), b"original").unwrap();
    writer.handle(remove());
    let resume = tokio::time::timeout(Duration::from_secs(5), paused).await.unwrap().unwrap();
    let late = editor.writing.watch("/tree/a");
    assert!(editor.reserve_write("/tree/a").is_none());
    std::fs::write(root.join("tree/new"), b"added").unwrap();
    resume.send(()).unwrap();
    assert!(matches!(next_edit_reply(&replies).await, Reply::Failed { .. }));
    assert!(!revision.current());
    assert!(!late.current());
    assert!(!root.join("tree/a").exists());
    assert!(editor.reserve_write("/tree/a").is_some());
}

#[tokio::test]
async fn replaced_navigation_closes_directory_handle() {
    for tree in [false, true] {
        let root = temp_ssh_dir();
        std::fs::create_dir(root.join("tree")).unwrap();
        let mut fs = Fs::new(root);
        let (notify, paused) = tokio::sync::oneshot::channel();
        let (events, mut handles) = tokio::sync::mpsc::unbounded_channel();
        fs.first_change = Some(notify);
        fs.dir_events = Some(events);
        let (files, replies) = channel_files(fs, transfer_slots()).await;
        let list = |id| Request::List { id, paths: vec!["/tree".into()] };
        files.handle(if tree { Request::Download { id: 1, remote: "/tree".into(), dir: temp_ssh_dir(), choice: Collision::KeepBoth } } else { list(1) });
        let resume = tokio::time::timeout(Duration::from_secs(5), paused).await.unwrap().unwrap();
        assert_eq!(handles.try_recv(), Ok(true));
        if tree {
            files.handle(Request::Cancel { id: 1 });
            assert!(matches!(next_edit_reply(&replies).await, Reply::Failed { id: Some(1), .. }));
        } else {
            files.handle(list(2));
        }
        resume.send(()).unwrap();
        assert_eq!(tokio::time::timeout(Duration::from_secs(5), handles.recv()).await.unwrap(), Some(false));
        if tree { files.handle(list(2)); }
        assert!(matches!(next_edit_reply(&replies).await, Reply::Listing { id: 2, .. }));
        assert_eq!(handles.try_recv(), Ok(true));
        assert_eq!(handles.try_recv(), Ok(false));
        files.cancel_all();
    }
}

#[tokio::test]
async fn retired_reader_cannot_consume_the_next_generation() {
    let (notify, paused) = tokio::sync::oneshot::channel();
    let mut fs = Fs::new(temp_ssh_dir());
    fs.first_change = Some(notify);
    fs.dir_events = Some(tokio::sync::mpsc::unbounded_channel().0);
    let (old, _) = channel_files(fs, transfer_slots()).await;
    let client = ReadClient::new(old.reads.clone());
    let list = |id| client.submit(id, Request::List { id, paths: vec!["/".into()] }).unwrap();
    let first = list(1);
    old.dispatch_reads();
    let resume = tokio::time::timeout(Duration::from_secs(5), paused).await.unwrap().unwrap();
    old.retire();
    let root = temp_ssh_dir();
    std::fs::write(root.join("fresh"), b"new").unwrap();
    let (mut new, _) = channel_files(Fs::new(root), transfer_slots()).await;
    new.reads = old.reads.clone();
    let second = list(2);
    new.dispatch_reads();
    resume.send(()).unwrap();
    let receive = |rx: crossbeam_channel::Receiver<ReadReply>| async move {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match rx.try_recv() {
                    Ok(reply) => break reply,
                    Err(crossbeam_channel::TryRecvError::Empty) => tokio::task::yield_now().await,
                    Err(e) => panic!("{e}"),
                }
            }
        }).await.unwrap()
    };
    assert!(matches!(receive(first).await.reply, Reply::NavigationFailed { id: 1, .. }));
    let reply = receive(second).await;
    assert!(reply.lease.is_current());
    assert!(matches!(reply.reply, Reply::Listing { id: 2, entries, .. } if entries[0].name == "fresh"));
}

#[tokio::test]
async fn cancellation_reaches_both_waiters_and_late_observers() {
    let cancel = CancellationToken::new();
    let wait = || until_cancelled(&cancel, std::future::pending::<Result<(), String>>());
    let both = async { tokio::join!(wait(), wait()) };
    tokio::pin!(both);
    tokio::select! {
        biased;
        _ = &mut both => panic!(),
        _ = std::future::ready(()) => {}
    }
    cancel.cancel();
    let (a, b) = tokio::time::timeout(Duration::from_secs(5), both).await.unwrap();
    assert_eq!(a.unwrap_err(), "cancelled");
    assert_eq!(b.unwrap_err(), "cancelled");
    assert!(cancel.is_cancelled());
    assert_eq!(until_cancelled(&cancel, async { Ok(()) }).await.unwrap_err(), "cancelled");
}

#[tokio::test]
async fn an_open_edit_postpones_channel_replacement_and_keeps_saving() {
    let root = temp_ssh_dir();
    std::fs::write(root.join("conf"), b"original").unwrap();
    let (files, replies) = channel_files(Fs::new(root.clone()), transfer_slots()).await;
    files.handle(Request::Edit { id: 1, remote: "/conf".into(), dir: temp_ssh_dir() });
    let Reply::Editing { local, .. } = next_edit_reply(&replies).await else { panic!("expected editing") };
    files.recycle_when_idle();
    assert!(!files.recycle_pending());
    files.handle(Request::Mkdir { path: "/new".into() });
    assert!(matches!(next_edit_reply(&replies).await, Reply::Changed { .. }));
    std::fs::write(&local, b"edited").unwrap();
    assert!(matches!(next_edit_reply(&replies).await, Reply::Saved { id: 1, .. }));
    assert_eq!(std::fs::read(root.join("conf")).unwrap(), b"edited");
    assert!(!files.recycle_pending());
    files.handle(Request::Cancel { id: 1 });
    assert!(matches!(next_edit_reply(&replies).await, Reply::Failed { .. }));
    assert!(files.recycle_pending());
}
