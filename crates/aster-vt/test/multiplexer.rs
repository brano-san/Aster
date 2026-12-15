use super::*;

#[test]
fn transcripts_preserve_binary_output_and_commit_only_successful_responses() {
    let data = b"%session-changed $1 work\n%begin 1 4 1\nASTER:99 @1 1234,80x24,0,0,6 main shell\n%end 1 4 1\n%begin 2 5 1\nASTER:99 @9 1234,80x24,0,0,1 nope\n%error 2 5 1\n%output %6 hello\\033\\377\\012\n%window-close @1\n%exit\n";
    let mut reader = Reader::default();
    let mut events = Vec::new();
    for chunk in data.chunks(3) { reader.feed(chunk,|e| events.push(e)); }
    assert_eq!(events,[Event::Session,Event::Listed(99,1,Layout::Pane(6),"main shell".into()),Event::ListEnd(Some(99),true),Event::ListEnd(Some(99),false),Event::Output(6,b"hello\x1b\xff\n".to_vec()),Event::Closed(1),Event::Exit]);
}

#[test]
fn initial_capture_is_replayed_as_text_and_cursor_coordinates() {
    let data = b"%begin 1 4 1\nASTER-CAPTURE %5\n%end 1 4 1\n%begin 1 5 1\nfirst\n%exit\n%end 1 5 1\n%begin 1 6 1\nASTER-CURSOR %5 1 2\n%end 1 6 1\n";
    let mut reader = Reader::default();
    let mut events = Vec::new();
    assert_eq!(reader.feed(data,|e| events.push(e)),(data.len(),false));
    assert_eq!(events,[Event::Output(5,b"\x1b[2J\x1b[Hfirst\r\n%exit".to_vec()),Event::Output(5,b"\x1b[3;2H".to_vec())]);
}

#[test]
fn nested_layout_and_literal_hex_input_are_bounded_and_unambiguous() {
    let t = layout("abcd,80x24,0,0{40x24,0,0,1,39x24,41,0[39x11,41,0,2,39x12,41,12,3]}").unwrap();
    assert!(matches!(t,Layout::Split { horizontal:true,first:40,total:80,b,.. } if matches!(*b,Layout::Split { horizontal:false,.. })));
    assert!(layout("{}").is_none());
    assert!(layout("abcd,80x24,0,0{1x1,0,0,4").is_none());
    assert_eq!(input(8,b" '\n\x00\xff"),b"send-keys -H -t %8 20 27 0a 00 ff\n");
}

#[test]
fn replacing_a_control_mode_replay_emits_a_live_enter() {
    use crate::{Options, Size, Terminal, VtEvent};
    use std::sync::{Arc, Mutex};
    let events = Arc::new(Mutex::new(Vec::new()));
    let output = events.clone();
    let sink: Arc<dyn Fn(VtEvent) + Send + Sync> = Arc::new(move |e| if let VtEvent::Control(event) = e { output.lock().unwrap().push(event); });
    let mut live = Terminal::new(Size::new(20, 2), Options::default(), sink.clone());
    let mut replay = Terminal::new(live.size(), Options::default(), sink);
    replay.feed_replay(b"\x1bP1000p");
    assert!(events.lock().unwrap().is_empty());
    live.replace_with_replay(replay);
    assert_eq!(*events.lock().unwrap(), [Event::Enter]);
}

#[test]
fn empty_or_malformed_first_client_reply_finishes_the_initial_listing() {
    for data in [b"%begin 1 4 1\n%end 1 4 1\n".as_slice(), b"%begin 1 4 1\nbad\n%end 1 4 1\n"] {
        let mut reader = Reader::default();
        let mut events = Vec::new();
        reader.feed(data, |e| events.push(e));
        assert_eq!(events, [Event::ListEnd(None,!data.windows(3).any(|w| w == b"bad"))]);
    }
}

#[test]
fn listing_markers_correlate_empty_failed_and_incomplete_replies() {
    let events = |data: &[u8]| {
        let mut events = Vec::new();
        Reader::default().feed(data, |e| events.push(e));
        events
    };
    assert_eq!(events(b"%begin 1\nASTER-LIST 7\n%end 1\n%begin 2\n%end 2\n"), [Event::ListStart(7),Event::ListEnd(Some(7),true)]);
    assert_eq!(events(b"%begin 1\nASTER-LIST 7\n%error 1\n%begin 2\n%end 2\n"), [Event::ListEnd(Some(7),false),Event::ListEnd(None,true)]);
    assert_eq!(events(b"%begin 1\nASTER:7 @1 abcd,80x24,0,0,1 live\nASTER:7 @2 bad ignored\n%end 1\n"), [Event::Listed(7,1,Layout::Pane(1),"live".into()),Event::ListEnd(Some(7),false)]);
}

#[test]
fn cursor_flood_and_incomplete_capture_do_not_escape_response_bounds() {
    let mut r = Reader::default();
    let mut events = Vec::new();
    r.feed(b"%begin 1\n", |_| {});
    for _ in 0..2050 { r.feed(b"ASTER-CURSOR %2 3 4\n", |_| {}); }
    assert!(r.block.as_ref().unwrap().1.len() <= 2048);
    r.feed(b"%error 1\n%begin 2\n%end 2\n", |e| events.push(e));
    assert_eq!(events.last(), Some(&Event::ListEnd(None,true)));
    r.feed(b"%begin 3\nASTER-CAPTURE %1\n%end 3\n%begin 4\n", |_| {});
    r.feed(&vec![b'a';4*1024*1024], |_| {});
    r.feed(b"\n%end 4\n", |e| events.push(e));
    assert!(!events.iter().any(|e| matches!(e, Event::Output(..))));
}

#[test]
fn successful_end_does_not_publish_overflowed_cursor_prefix() {
    let mut r = Reader::default();
    let mut events = Vec::new();
    r.feed(b"%begin 1\n", |_| {});
    for _ in 0..2049 { r.feed(b"ASTER-CURSOR %2 3 4\n", |_| {}); }
    r.feed(b"%end 1\n%begin 2\n%end 2\n", |e| events.push(e));
    assert_eq!(events, [Event::ListEnd(None,false),Event::ListEnd(None,true)]);
}

#[test]
fn bounded_listing_layouts() {
    let mut r = Reader::default();
    let children = (0..64).map(|id| format!("1x1,0,0,{id}")).collect::<Vec<_>>().join(",");
    let line = format!("ASTER:7 @1 abcd,127x1,0,0{{{children}}} name\n");
    r.feed(b"%begin 1\n",|_| panic!());
    for _ in 0..2048 { r.feed(line.as_bytes(),|_| panic!()); }
    let count = r.block.as_ref().unwrap().1.len();
    let bytes = count * 126 * std::mem::size_of::<Layout>();
    eprintln!("layout bytes {bytes}");
    assert_eq!(count,33);
    let mut events = Vec::new();
    r.feed(b"%end 1\n%begin 2\nASTER:9 @3 abcd,1x1,0,0,3 one\n%end 2\n",|e| events.push(e));
    assert_eq!(events[33..],[Event::ListEnd(Some(7),true),Event::Listed(9,3,Layout::Pane(3),"one".into()),Event::ListEnd(Some(9),true)]);
}

#[test]
fn truncated_valid_listing_completes_and_can_reenter() {
    for (count,bad) in [(33,false),(34,false),(2048,false),(34,true)] {
        let mut reader = Reader::default();
        for _ in 0..2 {
            let mut events = Vec::new();
            reader.feed(b"%begin 1\n",|_| panic!());
            for id in 0..count {
                let w = if bad && id==33 { 0 } else { 1 };
                reader.feed(format!("ASTER:7 @{id} abcd,{w}x1,0,0,{id} name\n").as_bytes(),|_| panic!());
            }
            reader.feed(b"%end 1\n%exit\n",|e| events.push(e));
            assert_eq!(events[33..],[Event::ListEnd(Some(7),!bad),Event::Exit]);
        }
    }
}
