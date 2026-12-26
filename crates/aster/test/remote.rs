use super::*;
use std::io::Read;

#[test]
fn ssh_channel_output_places_sixel_without_a_pseudoconsole() {
    let (out, rx) = crossbeam_channel::unbounded();
    let (_input, keys) = tokio::sync::mpsc::unbounded_channel();
    let console = aster_ssh::console::Console::new(out,keys,(80,24));
    console.write(b"ab\x1bPq!3~\x1b\\tail".to_vec());
    drop(console);
    let mut reader = Output::new(rx, None);
    let terminal = aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80,24),Default::default(),Arc::new(|_| {})));
    let mut bytes = [0; 5];
    loop {
        let n = reader.read(&mut bytes).unwrap();
        if n == 0 { break; }
        aster_vt::Terminal::feed_shared(&terminal,&bytes[..n],|_,_| {});
    }
    let term = terminal.lock();
    let img = term.visible_images().next().unwrap();
    assert_eq!((img.row,img.column,img.pixels),(0,2,[3,6]));
    assert!(term.screen_text().contains("tail"));
}

#[test]
fn a_password_typed_for_the_client_keeps_the_login_script() {
    use aster_core::profile::{LoginStep, Stream};
    const WAIT: std::time::Duration = std::time::Duration::from_secs(5);
    let options = Stream { login: Some(vec![
        LoginStep { expect: "$ ".into(), send: r"sudo -i\r".into(), ..Default::default() },
        LoginStep { expect: "password:".into(), send: r"hunter2\r".into(), ..Default::default() },
    ]), ..Default::default() };
    let (input, mut queue) = tokio::sync::mpsc::unbounded_channel();
    let (output, shown) = crossbeam_channel::unbounded();
    let shell_open = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let spawned = Spawned {
        pty: Box::new(Channel { input: input.clone(), shell_open: shell_open.clone() }),
        reader: Box::new(Output::new(shown, None)),
        writer: Box::new(Keys(input)), raw: None, wait: Box::new(|| Some(0)),
    };
    let mut session = crate::stream::Prepared::new(Some(&options)).unwrap().wrap(spawned);
    session.writer.write_all(b"pw\r").unwrap();
    assert!(matches!(queue.blocking_recv(), Some(Input::Typed(_))));
    assert_eq!(queue.blocking_recv(), Some(Input::Data(b"pw\r".to_vec())));
    shell_open.store(true, std::sync::atomic::Ordering::Release);
    output.send(b"u@h:~$ ".to_vec()).unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    let reply = loop {
        if let Ok(reply) = queue.try_recv() { break reply; }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert_eq!(reply, Input::Data(b"sudo -i\r".to_vec()));
    assert!(!session.pty.login_ready());
    session.writer.write_all(b"s").unwrap();
    assert!(session.pty.login_ready());
    assert_eq!(queue.blocking_recv(), Some(Input::Data(b"s".to_vec())));
    output.send(b"other password:".to_vec()).unwrap();
    drop(output);
    session.reader.read_to_end(&mut Vec::new()).unwrap();
    assert!(queue.try_recv().is_err());
}

#[test]
fn downloads_use_the_session_directory_after_navigation() {
    let path = PathBuf::from("chosen");
    let list = FileRequest::List { id: 1, paths: vec!["/remote".into()] };
    assert!(matches!(file_request(list, &path), sftp::Request::List { id: 1, .. }));
    let get = FileRequest::Download { id: 2, remote: "/remote/file".into(), choice: aster_proto::download::Collision::KeepBoth };
    assert!(matches!(file_request(get, &path), sftp::Request::Download { dir, id: 2, .. } if dir == path));
}

#[test]
fn remote_view_reply_follows_moved_split() {
    use aster_core::file_viewer::Document;
    let (source, _requests) = tokio::sync::mpsc::unbounded_channel();
    let (reconnected, _new_requests) = tokio::sync::mpsc::unbounded_channel();
    let (send, received) = crossbeam_channel::bounded(1);
    for result in [Ok(Arc::new(Document::from_text("loaded".into(), false))), Err("closed".into())] {
        let reply = FileReply::Viewed { remote: "/notes".into(), target: Some(5), result };
        send.send((source.clone(), reply)).unwrap();
        let (origin, reply) = received.recv().unwrap();
        for (session, viewer) in [(1, 2), (2, 1)] {
            let routed = reply_window(session, Some(&source), &origin, &reply, |pane| (pane == 5).then_some(viewer));
            assert_eq!(routed, Some(viewer));
        }
        assert_eq!(reply_window(1, Some(&source), &origin, &reply, |_| None), None);
        assert_eq!(reply_window(1, Some(&reconnected), &origin, &reply, |_| panic!()), None);
        assert_eq!(reply_window(1, None, &origin, &reply, |_| panic!()), None);
    }
    let progress = FileReply::Progress { id: 1, done: 1, total: 3 };
    assert_eq!(reply_window(2, Some(&source), &source, &progress, |_| panic!()), Some(2));
}

#[test]
fn proxy_script_is_one_prepared_argument() {
    #[cfg(windows)]
    use aster_platform_windows::Windows as Native;
    #[cfg(target_os = "linux")]
    use aster_platform_linux::Linux as Native;
    let script = "example --host 'two words'";
    let command = <Native as aster_platform::Platform>::proxy_command(script).unwrap();
    let switch = if cfg!(windows) { "/C" } else { "-c" };
    assert!(command.get_args().eq([switch, script]));
}

#[test]
fn closed_ssh_events_do_not_discard_the_last_download_before_exit() {
    let (files, replies) = crossbeam_channel::unbounded();
    let (events, updates) = crossbeam_channel::unbounded::<aster_ssh::console::SshEvent>();
    let (ended, exits) = crossbeam_channel::unbounded();
    let mut messages = Vec::new();
    drop(events);
    files.send(sftp::Reply::Downloaded { id: 8, local: "result".into() }).unwrap();
    ended.send((1, 2, 3, Some(0))).unwrap();
    forward(replies, updates, exits, crossbeam_channel::never(), |update| {
        messages.push(match update {
            Update::File(FileReply::Downloaded { id: 8, .. }) => "file",
            Update::Exit((1, 2, 3, Some(0))) => "exit",
            _ => panic!(),
        });
        true
    });
    assert_eq!(messages, ["file", "exit"]);
}

#[test]
fn ssh_requires_both_workers_before_connecting() {
    let stream = aster_core::profile::Stream { timestamps: Some(true), ..Default::default() };
    for count in 0..2 {
        crate::worker::fail_after(count);
        assert!(prepare(Some(&stream), 1).is_err());
    }
    assert!(prepare(None, 1).is_ok());
}

#[test]
fn stalled_ui_gets_latest_progress_for_each_transfer_before_terminals() {
    let mut delivered = Vec::new();
    let mut pending = Pending::default();
    let mut deliver = |update| {
        if let Some(message) = pending.enqueue(update) { delivered.push(message); }
    };
    for done in 1..=10 {
        for id in 1..=8 { deliver(Update::File(FileReply::Progress { id, done, total: 11 })); }
    }
    deliver(Update::File(FileReply::Downloaded { id: 1, local: "result".into() }));
    deliver(Update::Exit((1, 2, 3, Some(0))));
    eprintln!("MEASURE remote wake_requests={}", delivered.len());
    assert_eq!(delivered.len(), 10);
    for (i, update) in delivered.into_iter().map(Delivery::take).enumerate() {
        match update {
            Update::File(FileReply::Progress { id, done: 10, .. }) => assert_eq!(id, i as u64 + 1),
            Update::File(FileReply::Downloaded { id: 1, .. }) => assert_eq!(i, 8),
            Update::Exit(_) => assert_eq!(i, 9),
            _ => panic!(),
        }
    }
}

#[test]
fn consumed_progress_is_queued_again_and_sessions_do_not_mix() {
    let mut a = Pending::default();
    let mut b = Pending::default();
    let update = || Update::File(FileReply::Progress { id: 4, done: 2, total: 8 });
    let first = a.enqueue(update()).unwrap();
    assert!(b.enqueue(update()).is_some());
    assert!(a.enqueue(update()).is_none());
    first.take();
    assert!(a.enqueue(update()).is_some());
}

#[test]
fn key_file_order_builds_a_bounded_number_of_sort_keys() {
    let mut list: Vec<_> = (0..4096).map(|i| (format!("Key-{:04}", i * 701 % 4096), i % 3 == 0)).collect();
    list.extend([("a".into(), false), ("A".into(), false), ("a".into(), true)]);
    let mut expected = list.clone();
    expected.sort_by_key(|(name, dir)| (!dir, name.to_lowercase(), name.clone()));
    let (calls, _, bytes) = crate::session_writer::allocations(|| sort_key_files(&mut list));
    eprintln!("MEASURE key directory allocations={calls} bytes={bytes}");
    assert_eq!(list, expected);
    assert!(calls <= list.len() * 2 + 1);
}

#[test]
fn listing_passes_entries_without_rebuilding() {
    let entries = vec![sftp::Entry { name: "notes".into(), dir: false, link: false, size: 12, modified: None, mode: None }; 10000];
    let storage = entries.as_ptr();
    let reply = file_reply(sftp::Reply::Listing { id: 8, path: "/".into(), entries });
    let FileReply::Listing { id, entries, .. } = reply else { panic!() };
    assert_eq!(id, 8);
    assert_eq!(entries.as_ptr(), storage);
    assert_eq!(entries.len(), 10000);
}
