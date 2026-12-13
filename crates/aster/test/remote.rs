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
fn downloads_use_the_session_directory_after_navigation() {
    let path = PathBuf::from("chosen");
    let list = FileRequest::List { id: 1, paths: vec!["/remote".into()] };
    assert!(matches!(file_request(list, &path), sftp::Request::List { id: 1, .. }));
    let get = FileRequest::Download { id: 2, remote: "/remote/file".into(), choice: aster_proto::download::Collision::KeepBoth };
    assert!(matches!(file_request(get, &path), sftp::Request::Download { dir, id: 2, .. } if dir == path));
}
