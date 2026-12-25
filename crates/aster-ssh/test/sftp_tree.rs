use super::*;
use crate::test_server::{serve_files, sftp_session, temp_ssh_dir};

fn run(f: impl AsyncFnOnce(PathBuf, SftpSession)) { run_named(&[], f); }

fn run_named(names: &[(&'static str, &'static str)], f: impl AsyncFnOnce(PathBuf, SftpSession)) {
    let dir = temp_ssh_dir();
    std::fs::create_dir_all(dir.join("tree/sub")).unwrap();
    std::fs::write(dir.join("tree/a"), b"hello").unwrap();
    std::fs::write(dir.join("tree/sub/b"), b"world!").unwrap();
    let (port, server) = serve_files(Some(dir.clone()));
    server.names.lock().unwrap().extend(names.iter().copied());
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        f(dir.clone(), sftp_session(port).await).await;
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn folder_size_counts_all_entries() { run(async |_, s| { assert_eq!(size(&s, "/tree").await.unwrap(), Size { files: 2, dirs: 2, bytes: 11 }); }); }
#[test]
fn file_size_counts_one_file() { run(async |_, s| { assert_eq!(size(&s, "/tree/a").await.unwrap(), Size { files: 1, dirs: 0, bytes: 5 }); }); }
#[test]
fn local_size_matches_remote_size() { run(async |dir, s| { assert_eq!(local_size(&dir.join("tree")).await.unwrap(), size(&s, "/tree").await.unwrap()); }); }
#[test]
fn download_preserves_tree_and_reports_progress() { run(async |dir, s| {
    let mut progress = Vec::new();
    let root = download(&s, "/tree", &dir.join("out"), &mut |d, t| progress.push((d, t))).await.unwrap();
    assert_eq!(std::fs::read(root.join("a")).unwrap(), b"hello");
    assert_eq!(std::fs::read(root.join("sub/b")).unwrap(), b"world!");
    assert_eq!(progress.last(), Some(&(11, 11)));
}); }
#[test]
fn duplicate_download_uses_unique_root() { run(async |dir, s| {
    let out = dir.join("out");
    download(&s, "/tree", &out, &mut |_, _| {}).await.unwrap();
    assert_eq!(download(&s, "/tree", &out, &mut |_, _| {}).await.unwrap(), out.join("tree (1)"));
}); }
#[test]
fn download_copies_single_file() { run(async |dir, s| {
    let root = download(&s, "/tree/a", &dir.join("out"), &mut |_, _| {}).await.unwrap();
    assert_eq!(std::fs::read(root).unwrap(), b"hello");
}); }
#[test]
fn invalid_names_are_refused_before_the_first_byte() {
    for (shown, reason) in [("B", "the name clashes with another one in its folder"), ("aux", "invalid name"), ("a:b", "invalid name")] {
        run_named(&[("other", shown)], async |dir, s| {
            std::fs::write(dir.join("tree/sub/other"), b"?").unwrap();
            let out = dir.join("out");
            let kept = download(&s, "/tree/a", &out, &mut |_, _| {}).await.unwrap();
            let mut progress = Vec::new();
            let result = download(&s, "/tree", &out, &mut |d, t| progress.push((d, t))).await;
            if cfg!(windows) {
                let error = result.unwrap_err();
                assert!(error.to_lowercase() == format!("{:?}: {reason}", format!("/tree/sub/{shown}")).to_lowercase(), "{error}");
                assert!(progress.is_empty() && !out.join("tree").exists());
            } else {
                assert_eq!(std::fs::read(result.unwrap().join("sub").join(shown)).unwrap(), b"?");
            }
            assert_eq!(std::fs::read(kept).unwrap(), b"hello");
        });
    }
}
#[test]
fn a_backslash_name_can_be_removed() { run_named(&[("b", r"dev\x2ddisk")], async |dir, s| {
    assert_eq!(size(&s, "/tree").await.unwrap(), Size { files: 2, dirs: 2, bytes: 11 });
    assert_eq!(chmod(&s, "/tree", 0o755, true).await.unwrap(), 4);
    assert_eq!(remove(&s, "/tree").await.unwrap(), Size { files: 2, dirs: 2, bytes: 11 });
    assert!(!dir.join("tree").exists());
}); }
#[test]
fn missing_download_creates_nothing() { run(async |dir, s| {
    let out = dir.join("out");
    assert!(download(&s, "/absent", &out, &mut |_, _| {}).await.unwrap_err().contains("/absent"));
    assert!(!out.exists());
}); }
#[test]
fn upload_preserves_tree_and_progress() { run(async |dir, s| {
    std::fs::create_dir(dir.join("out")).unwrap();
    let mut progress = Vec::new();
    assert_eq!(upload(&s, &dir.join("tree"), "/out", &mut |d, t| progress.push((d, t))).await.unwrap(), "/out/tree");
    assert_eq!(std::fs::read(dir.join("out/tree/sub/b")).unwrap(), b"world!");
    assert_eq!(progress.last(), Some(&(11, 11)));
}); }
#[test]
fn upload_refuses_existing_root() { run(async |dir, s| {
    assert!(upload(&s, &dir.join("tree"), "/", &mut |_, _| {}).await.unwrap_err().contains("already exists"));
    assert_eq!(std::fs::read(dir.join("tree/a")).unwrap(), b"hello");
}); }
#[test]
fn upload_copies_single_file() { run(async |dir, s| {
    assert_eq!(upload(&s, &dir.join("tree/a"), "/", &mut |_, _| {}).await.unwrap(), "/a");
    assert_eq!(std::fs::read(dir.join("a")).unwrap(), b"hello");
}); }
#[test]
fn remove_deletes_tree_and_counts_entries() { run(async |dir, s| {
    assert_eq!(remove(&s, "/tree").await.unwrap(), Size { files: 2, dirs: 2, bytes: 11 });
    assert!(!dir.join("tree").exists());
}); }
#[test]
fn recursive_chmod_counts_all_objects() { run(async |dir, s| {
    assert_eq!(chmod(&s, "/tree", 0o750, true).await.unwrap(), 4);
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; assert_eq!(std::fs::metadata(dir.join("tree/a")).unwrap().permissions().mode() & 0o7777, 0o750); }
    #[cfg(not(unix))] let _ = dir;
}); }
#[test]
fn nonrecursive_chmod_changes_only_root() { run(async |_, s| { assert_eq!(chmod(&s, "/tree", 0o700, false).await.unwrap(), 1); }); }

#[test]
fn failed_download_removes_partial_tree() { run(async |dir, s| {
    let out = dir.join("out");
    let mut removed = false;
    let error = download(&s, "/tree", &out, &mut |done, _| {
        if !removed {
            let other = if done == 5 { "tree/sub/b" } else { "tree/a" };
            std::fs::remove_file(dir.join(other)).unwrap();
            removed = true;
        }
    }).await.unwrap_err();
    assert!(removed);
    assert!(error.contains("/tree/"));
    assert_eq!(std::fs::read_dir(out).unwrap().count(), 0);
}); }

#[test]
fn failed_upload_removes_partial_tree() { run(async |dir, s| {
    std::fs::create_dir(dir.join("out")).unwrap();
    let mut removed = false;
    let error = upload(&s, &dir.join("tree"), "/out", &mut |done, _| {
        if !removed {
            let other = if done == 5 { "tree/sub/b" } else { "tree/a" };
            std::fs::remove_file(dir.join(other)).unwrap();
            removed = true;
        }
    }).await.unwrap_err();
    assert!(removed);
    assert!(!error.is_empty());
    assert!(!dir.join("out/tree").exists());
}); }

#[test]
fn cancelled_upload_keeps_independently_added_files() { run(async |dir, s| {
    std::fs::create_dir(dir.join("out")).unwrap();
    let cancel = CancellationToken::new();
    let target = dir.join("out/tree");
    let mut added = false;
    let result = upload_with_cancel(&s, &dir.join("tree"), "/out", &mut |_, _| {
        if !added {
            std::fs::write(target.join("keep"), b"independent").unwrap();
            cancel.cancel();
            added = true;
        }
    }, Some(&cancel)).await;
    assert!(result.unwrap_err().contains("cancelled"));
    assert_eq!(std::fs::read(target.join("keep")).unwrap(), b"independent");
    assert!(!target.join("a").exists());
    assert!(!target.join("sub").exists());
}); }

#[test]
fn download_accepts_trailing_slash() { run(async |dir, s| {
    let root = download(&s, "/tree/", &dir.join("out"), &mut |_, _| {}).await.unwrap();
    assert_eq!(std::fs::read(root.join("a")).unwrap(), b"hello");
}); }

#[test]
fn download_accepts_remote_root() { run(async |dir, s| {
    let out = temp_ssh_dir();
    let root = download(&s, "/", &out, &mut |_, _| {}).await.unwrap();
    assert_eq!(std::fs::read(root.join("tree/a")).unwrap(), b"hello");
    assert!(dir.join("tree").exists());
    std::fs::remove_dir_all(out).unwrap();
}); }

#[test]
fn download_accepts_current_directory() { run(async |_, s| {
    let out = temp_ssh_dir();
    let result = download(&s, ".", &out, &mut |_, _| {}).await;
    if let Ok(root) = &result {
        assert_eq!(std::fs::read(root.join("tree/a")).unwrap(), b"hello");
        assert_eq!(std::fs::read(root.join("tree/sub/b")).unwrap(), b"world!");
    }
    std::fs::remove_dir_all(out).unwrap();
    result.unwrap();
}); }

#[cfg(unix)]
#[test]
fn recursive_chmod_restricts_children_before_parents() { run(async |dir, s| {
    use std::os::unix::fs::PermissionsExt;
    for mode in [0o600, 0] {
        let result = chmod(&s, "/tree", mode, true).await;
        let mut actual = Vec::new();
        for path in ["tree", "tree/sub", "tree/a", "tree/sub/b"] {
            let path = dir.join(path);
            actual.push(std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777);
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(result.unwrap(), 4);
        assert_eq!(actual, vec![mode; 4]);
    }
}); }

#[test]
fn large_files_transfer_in_chunks_with_exact_bytes() { run(async |dir, s| {
    let bytes: Vec<u8> = (0..150_000).map(|n| n as u8).collect();
    std::fs::write(dir.join("large"), &bytes).unwrap();
    let mut progress = Vec::new();
    let downloaded = download(&s, "/large", &dir.join("out"), &mut |d, t| progress.push((d, t))).await.unwrap();
    assert_eq!(std::fs::read(&downloaded).unwrap(), bytes);
    assert!(progress.len() >= 3);
    assert_eq!(progress.last(), Some(&(150_000, 150_000)));
    std::fs::create_dir(dir.join("uploaded")).unwrap();
    progress.clear();
    upload(&s, &downloaded, "/uploaded", &mut |d, t| progress.push((d, t))).await.unwrap();
    assert_eq!(std::fs::read(dir.join("uploaded/large")).unwrap(), bytes);
    assert!(progress.len() >= 3);
    assert_eq!(progress.last(), Some(&(150_000, 150_000)));
}); }

#[cfg(unix)]
#[test]
fn local_links_are_not_counted_or_uploaded() { run(async |dir, s| {
    std::os::unix::fs::symlink(dir.join("tree"), dir.join("tree/sub/loop")).unwrap();
    assert_eq!(local_size(&dir.join("tree")).await.unwrap(), Size { files: 2, dirs: 2, bytes: 11 });
    std::fs::create_dir(dir.join("out")).unwrap();
    upload(&s, &dir.join("tree"), "/out", &mut |_, _| {}).await.unwrap();
    assert!(!dir.join("out/tree/sub/loop").exists());
}); }

#[cfg(unix)]
#[test]
fn remote_links_are_skipped_and_removed_without_touching_targets() {
    use russh_sftp::protocol::*;
    use std::os::unix::fs::PermissionsExt;
    struct Links { fs: crate::test_server::Fs }
    macro_rules! delegate {
        ($name:ident, $result:ty, $( $arg:ident: $ty:ty ),*) => {
            async fn $name(&mut self, $( $arg: $ty ),*) -> Result<$result, Self::Error> {
                russh_sftp::server::Handler::$name(&mut self.fs, $( $arg ),*).await
            }
        };
    }
    impl russh_sftp::server::Handler for Links {
        type Error = StatusCode;
        fn unimplemented(&self) -> Self::Error { StatusCode::OpUnsupported }
        async fn lstat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
            let meta = std::fs::symlink_metadata(self.fs.checked(&path, true)?).map_err(|_| StatusCode::NoSuchFile)?;
            let mut attrs = FileAttributes::empty();
            attrs.permissions = Some(meta.permissions().mode());
            attrs.size = Some(meta.len());
            Ok(Attrs { id, attrs })
        }
        delegate!(opendir, Handle, id: u32, path: String);
        delegate!(readdir, Name, id: u32, handle: SftpHandle);
        delegate!(open, Handle, id: u32, filename: String, pflags: OpenFlags, attrs: FileAttributes);
        delegate!(read, Data, id: u32, handle: SftpHandle, offset: u64, len: u32);
        delegate!(close, Status, id: u32, handle: SftpHandle);
        delegate!(remove, Status, id: u32, filename: String);
        delegate!(rmdir, Status, id: u32, path: String);
    }
    let root = temp_ssh_dir();
    std::fs::create_dir(root.join("tree")).unwrap();
    std::fs::create_dir(root.join("target")).unwrap();
    std::fs::write(root.join("tree/a"), b"hello").unwrap();
    std::fs::write(root.join("target/keep"), b"safe").unwrap();
    std::os::unix::fs::symlink(root.join("target"), root.join("tree/link")).unwrap();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let (client, server) = tokio::io::duplex(65536);
        let task = tokio::spawn(russh_sftp::server::run(server, Links { fs: crate::test_server::Fs::new(root.clone()) }));
        let s = SftpSession::new(client).await.unwrap();
        assert_eq!(size(&s, "/tree").await.unwrap(), Size { files: 1, dirs: 1, bytes: 5 });
        let downloaded = download(&s, "/tree", &root.join("out"), &mut |_, _| {}).await.unwrap();
        assert!(!downloaded.join("link").exists());
        assert_eq!(std::fs::read(downloaded.join("a")).unwrap(), b"hello");
        assert_eq!(remove(&s, "/tree").await.unwrap(), Size { files: 2, dirs: 1, bytes: 5 });
        assert_eq!(std::fs::read(root.join("target/keep")).unwrap(), b"safe");
        task.abort();
        let _ = task.await;
    });
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn traversal_stops_before_excessive_depth() {
    let dir = temp_ssh_dir();
    let mut child = dir.clone();
    for _ in 0..65 { child.push("d"); }
    std::fs::create_dir_all(&child).unwrap();
    let rejected = local_tree(&dir, &CancellationToken::new()).is_err();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(rejected);
}

#[test]
fn tree_limits_and_unrepresentable_totals_are_bounded() {
    let mut meta = russh_sftp::protocol::FileAttributes::empty();
    meta.permissions = Some(0o100644);
    meta.size = Some(u64::MAX);
    assert_eq!(remote_size(&[("a".into(), meta.clone()), ("b".into(), meta)]).bytes, u64::MAX);
    assert!(TreeBudget { count: 100_000, bytes: 0 }.include(1, 1).is_err());
    assert!(TreeBudget::default().include(1, usize::MAX).is_err());
}

#[test]
fn cancelled_tree_scan_stops_before_reading_the_root() { run(async |dir, s| {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let result = upload_with_cancel(&s, &dir.join("missing"), "/", &mut |_, _| {}, Some(&cancel)).await;
    assert_eq!(result.unwrap_err(), "cancelled");
}); }

#[test]
fn changed_upload_root_rolls_back_reserved_directory() { run(async |dir, s| {
    s.create_dir("/reserved").await.unwrap();
    let result = upload_reserved(&s, &dir.join("tree/a"), "/reserved", &mut |_, _| {}, &CancellationToken::new()).await;
    assert!(result.is_err());
    assert!(!dir.join("reserved").exists());
}); }

#[cfg(unix)]
#[test]
fn root_directory_symlink_never_reports_empty_upload() { run(async |dir, s| {
    let link = dir.join("link");
    std::os::unix::fs::symlink(dir.join("tree"), &link).unwrap();
    s.create_dir("/out").await.unwrap();
    assert!(upload(&s, &link, "/out", &mut |_, _| {}).await.is_err());
    s.create_dir("/out/link").await.unwrap();
    assert!(upload_reserved(&s, &link, "/out/link", &mut |_, _| {}, &CancellationToken::new()).await.is_err());
    assert!(!dir.join("out/link").exists());
    let (send, receive) = crossbeam_channel::unbounded();
    let files = crate::sftp::Files::new(s, send);
    files.handle(crate::sftp::Request::Upload { id: 2, local: link, dir: "/out".into(), choice: aster_proto::download::Collision::KeepBoth });
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Ok(reply) = receive.try_recv() { break reply; }
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
    assert!(matches!(reply, crate::sftp::Reply::Failed { error, .. } if error.contains("symbolic link")));
    assert!(!dir.join("out/link").exists());
}); }

#[tokio::test]
async fn metadata_batches_bound_inflight_work_and_preserve_order() {
    let mut pending = (0..1000).rev().collect::<Vec<_>>();
    let mut ordered = Vec::new();
    let active = std::cell::Cell::new(0);
    let peak = std::cell::Cell::new(0);
    let mut rounds = 0;
    while !pending.is_empty() {
        let (active, peak) = (&active, &peak);
        let results = batch(&mut pending, |value| async move {
            active.set(active.get() + 1);
            peak.set(peak.get().max(active.get()));
            tokio::task::yield_now().await;
            active.set(active.get() - 1);
            Ok(value)
        }).await.unwrap();
        ordered.extend(results.into_iter().flatten());
        rounds += 1;
    }
    assert_eq!(ordered, (0..1000).collect::<Vec<_>>());
    assert_eq!((peak.get(), rounds), (8, 125));
    let tail = batch(&mut vec![1], |n| async move { Ok(n) }).await.unwrap();
    assert_eq!(tail.iter().flatten().count(), 1);
    let bad = batch(&mut vec![1, 2], |n| async move { if n == 1 { Err("failed".into()) } else { Ok(n) } }).await;
    assert_eq!(bad.unwrap_err(), "failed");
}

#[test]
fn cancel_queued_scan_rolls_back_before_worker_release() { run(async |dir, s| {
    let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
    let held = slots.acquire_many(8).await.unwrap();
    crate::file_work::TEST_SLOTS.scope(slots.clone(), async {
        s.create_dir("/reserved").await.unwrap();
        let cancel = CancellationToken::new();
        let check = async {
            let path = dir.join("tree");
            let mut progress = |_, _| {};
            let job = upload_reserved(&s, &path, "/reserved", &mut progress, &cancel);
            tokio::pin!(job);
            tokio::select! {
                biased;
                _ = &mut job => panic!(),
                _ = std::future::ready(()) => {}
            }
            cancel.cancel();
            assert_eq!(job.await.unwrap_err(), "cancelled");
            assert!(!dir.join("reserved").exists());
        };
        tokio::time::timeout(std::time::Duration::from_secs(3), check).await.unwrap();
    }).await;
    drop(held);
}); }

#[tokio::test]
async fn remote_tree_pipelines_metadata_requests() {
    use tokio::io::AsyncReadExt;
    let root = temp_ssh_dir();
    std::fs::create_dir(root.join("tree")).unwrap();
    for i in 0..1000 { std::fs::File::create(root.join(format!("tree/f{i}"))).unwrap(); }
    let mut baseline = Vec::new();
    for width in [1, 8] {
        let (client, requests) = tokio::io::duplex(262144);
        let (relay, server) = tokio::io::duplex(262144);
        let service = tokio::spawn(russh_sftp::server::run(server, crate::test_server::Fs::new(root.clone())));
        let (mut input, mut answer) = tokio::io::split(requests);
        let (mut responses, mut output) = tokio::io::split(relay);
        let replies = tokio::spawn(async move { tokio::io::copy(&mut responses, &mut answer).await });
        let packets = tokio::spawn(async move {
            let mut first = true;
            let mut rounds = Vec::new();
            let mut group = Vec::new();
            while rounds.len() * width < 1000 {
                let size = input.read_u32().await.unwrap();
                let mut packet = vec![0; size as usize];
                input.read_exact(&mut packet).await.unwrap();
                if packet[0] == 7 && !std::mem::take(&mut first) {
                    group.push(packet);
                    if group.len() < width { continue; }
                    rounds.push(group.len());
                    for request in group.drain(..) {
                        output.write_u32(request.len() as u32).await.unwrap();
                        output.write_all(&request).await.unwrap();
                    }
                } else {
                    output.write_u32(size).await.unwrap();
                    output.write_all(&packet).await.unwrap();
                }
            }
            (input, output, rounds)
        });
        let session = SftpSession::new(client).await.unwrap();
        let paths = tokio::time::timeout(std::time::Duration::from_secs(60), async {
            if width == 1 {
                session.symlink_metadata("/tree").await.unwrap();
                let mut paths = Vec::new();
                for entry in session.read_dir("/tree").await.unwrap() {
                    let path = join("/tree", &entry.file_name());
                    session.symlink_metadata(&path).await.unwrap();
                    paths.push(path);
                }
                paths.reverse();
                paths
            } else {
                remote_tree(&session, "/tree").await.unwrap().into_iter().skip(1).map(|(path, _)| path).collect()
            }
        }).await.unwrap();
        assert_eq!(paths.len(), 1000);
        if width == 1 { baseline = paths; } else { assert_eq!(paths, baseline); }
        let (_input, _output, rounds) = packets.await.unwrap();
        assert_eq!(rounds, vec![width; 1000 / width]);
        replies.abort();
        service.abort();
        let _ = replies.await;
        let _ = service.await;
    }
}

#[test]
fn a_slow_link_neither_fails_downloads_nor_starves_a_listing() {
    let dir = temp_ssh_dir();
    const SIZE: usize = 5 * 1024 * 1024;
    for name in ["one", "two"] { std::fs::write(dir.join(name), vec![7; SIZE]).unwrap(); }
    let (port, _server_port) = serve_files(Some(dir.clone()));
    assert!(crate::sftp::protocol().request_timeout_secs >= 120);
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap().block_on(async {
        let link = crate::test_server::Link { rate: Some(2 * 1024 * 1024), delay: std::time::Duration::ZERO, stalled: Default::default() };
        let config = russh_sftp::client::Config { request_timeout_secs: 3, ..crate::sftp::protocol() };
        let s = crate::test_server::sftp_session_with(link.to(port).await, config).await;
        let out = dir.join("out");
        let (mut quiet, mut silent) = (|_, _| {}, |_, _| {});
        let listing = async {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            s.read_dir("/").await.map(|entries| entries.count()).map_err(|error| error.to_string())
        };
        let (one, two, listed) = tokio::join!(download(&s, "/one", &out, &mut quiet), download(&s, "/two", &out, &mut silent), listing);
        for path in [one, two] { assert_eq!(std::fs::metadata(path.unwrap()).unwrap().len(), SIZE as u64); }
        assert_eq!(listed, Ok(3));
    });
}
