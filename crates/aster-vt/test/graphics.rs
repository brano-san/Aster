use super::*;
use crate::{Options, Scroll, Size, Terminal};
use std::sync::{Arc, Mutex};

fn terminal() -> Terminal {
    let mut term = Terminal::new(Size::new(12,4),Options { scrollback: 2, ..Default::default() },Arc::new(|_| {}));
    term.set_cell_pixels(8,16);
    term
}

#[test]
fn visible_animation_obeys_frame_gaps_composition_and_memory_limits() {
    use std::time::{Duration, Instant};
    let mut t = terminal();
    t.feed(b"\x1b_Ga=T,f=24,s=2,v=1,i=9,C=1;AQIDBAUG\x1b\\");
    t.feed(b"\x1b_Ga=f,f=24,s=1,v=1,i=9,x=1,c=1,z=30;BwgJ\x1b\\");
    t.feed(b"\x1b_Ga=a,i=9,r=1,z=10,s=3\x1b\\");
    let now = Instant::now();
    assert_eq!(t.animate_images(now), Some(now + Duration::from_millis(10)));
    assert_eq!(t.visible_images().next().unwrap().bitmap.rgba,[1,2,3,255,4,5,6,255]);
    assert_eq!(t.animate_images(now + Duration::from_millis(10)),Some(now + Duration::from_millis(40)));
    assert_eq!(t.visible_images().next().unwrap().bitmap.rgba,[1,2,3,255,7,8,9,255]);
    t.feed(b"\x1b_Ga=c,c=1,r=2,i=9,X=1,w=1,h=1\x1b\\\x1b_Ga=a,c=1,s=1,i=9\x1b\\");
    assert_eq!(t.animate_images(now), None);
    assert_eq!(t.visible_images().next().unwrap().bitmap.rgba,[7,8,9,255,4,5,6,255]);
    for _ in 0..70 { t.feed(b"\x1b_Ga=f,f=24,s=1,v=1,i=9;BwgJ\x1b\\"); }
    let full = t.image_memory();
    t.feed(b"\x1b_Ga=f,f=24,s=1,v=1,i=9;BwgJ\x1b\\");
    assert_eq!(t.image_memory(), full);
    t.feed(b"\x1b_Ga=a,r=65,c=65,i=9\x1b\\");
    assert_eq!(t.visible_images().next().unwrap().bitmap.rgba,[7,8,9,255,4,5,6,255]);
    t.feed(b"\x1b_Ga=a,s=3,i=9\x1b\\\x1b[?1049h");
    assert_eq!(t.animate_images(now), None);
}

#[test]
fn file_transfers_use_the_session_reader_and_return_one_error_for_unreadable_data() {
    fn read(path: &std::path::Path, remove: bool, limit: usize) -> std::io::Result<Vec<u8>> {
        assert_eq!(path, std::path::Path::new("/test"));
        assert_eq!(limit, 36*MIB);
        Ok(if remove { vec![1,2,3] } else { vec![] })
    }
    let cancel = AtomicBool::new(false);
    let mut f = fields(b"t=t,f=24,s=1,v=1", ',').unwrap();
    assert_eq!(decode_apc(&f,b"L3Rlc3Q=",&cancel,Some(read)).unwrap().rgba,[1,2,3,255]);
    assert_eq!(decode_apc(&f,b"L3Rlc3Q=",&cancel,None),Err("EBADF:invalid image file"));
    f.insert("t".into(),"f".into());
    assert_eq!(decode_apc(&f,b"L3Rlc3Q=",&cancel,Some(read)),Err("EBADF:invalid image file"));
}

#[test]
fn placements_crop_scale_offset_and_sort_against_text() {
    let mut t = terminal();
    t.feed(b"\x1b_Ga=t,f=24,s=2,v=1,i=3;AQIDBAUG\x1b\\");
    t.feed(b"\x1b_Ga=p,i=3,p=1,x=1,w=1,h=1,c=2,r=1,X=2,Y=3,z=12,C=1\x1b\\");
    t.feed(b"\x1b_Ga=p,i=3,p=2,z=-4,C=1\x1b\\text");
    let images: Vec<_> = t.visible_images().collect();
    assert_eq!(images.len(), 2);
    assert_eq!(images[0].z, -4);
    assert_eq!((images[1].z,images[1].offset,images[1].pixels,images[1].uv), (12,[2,3],[14,13],[0.5,0.0,1.0,1.0]));
}

#[test]
fn placeholder_tiles_decode_color_high_id_and_inherit_the_next_column() {
    let mut t = terminal();
    let id = (2 << 24) + 42;
    t.feed(format!("\x1b_Ga=T,U=1,f=24,s=2,v=1,i={id},c=2,r=1;AQIDBAUG\x1b\\").as_bytes());
    assert_eq!(t.visible_images().count(), 0);
    t.feed("\x1b[38;2;0;0;42m\u{10eeee}\u{305}\u{305}\u{30e}\u{10eeee}".as_bytes());
    let images: Vec<_> = t.visible_images().collect();
    assert_eq!(images.len(), 2);
    assert_eq!((images[0].column, images[1].column), (0,1));
    assert_eq!(images[0].uv, [0.0,0.0,0.5,1.0]);
    assert_eq!(images[1].uv, [0.5,0.0,1.0,1.0]);
}

#[test]
fn direct_graphics_handles_chunks_queries_placements_and_deletion() {
    let replies = Arc::new(Mutex::new(Vec::new()));
    let output = replies.clone();
    let mut t = Terminal::new(Size::new(12,4),Options::default(),Arc::new(move |e| if let VtEvent::Write(b) = e { output.lock().unwrap().extend(b); }));
    for b in b"\x1b_Ga=T,f=24,s=1,v=1,i=7,p=4,m=1;AQ\x1b\\\x1b_Gm=0;ID\x1b\\" { t.feed(&[*b]); }
    let img = t.visible_images().next().unwrap();
    assert_eq!(img.bitmap.rgba,[1,2,3,255]);
    assert!(replies.lock().unwrap().ends_with(b"i=7,p=4;OK\x1b\\"));
    t.feed(b"\x1b_Ga=d,d=i,i=7,p=4\x1b\\");
    assert_eq!(t.visible_images().count(),0);
    t.feed(b"\x1b_Ga=p,i=7,p=3,c=2,r=1,C=1\x1b\\");
    assert_eq!(t.visible_images().next().unwrap().pixels,[16,16]);
    t.feed(b"\x1b_Ga=d,d=C\x1b\\");
    assert_eq!(t.image_memory(),0);
    t.feed(b"\x1b_Ga=p,i=7,q=1\x1b\\");
    assert!(replies.lock().unwrap().ends_with(b"ENOENT:image not found\x1b\\"));
    t.feed(b"\x1b[c\x1b[?1;1S\x1b[?2;1S");
    assert!(replies.lock().unwrap().ends_with(b"\x1b[?6;4c\x1b[?1;0;256S\x1b[?2;0;96;64S"));
    t.configure_images(false,320);
    t.feed(b"\x1b[c\x1b[?1;1S\x1bPq~\x1b\\text");
    assert!(replies.lock().unwrap().ends_with(b"\x1b[?6c"));
    assert_eq!(t.image_memory(),0);
    assert!(t.screen_text().contains("text"));
}

#[test]
fn inline_dimensions_and_png_survive_stream_boundaries() {
    let encoded = b"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
    let mut t = terminal();
    let mut png = Vec::new();
    {
        let encoder = png::Encoder::new(&mut png,1,1);
        encoder.write_header().unwrap().write_image_data(&[127]).unwrap();
    }
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut valid = Vec::new();
    for b in png.chunks(3) {
        let v = u32::from_be_bytes([0,b[0],*b.get(1).unwrap_or(&0),*b.get(2).unwrap_or(&0)]);
        for (i,shift) in [18,12,6,0].into_iter().enumerate() { valid.push(if i <= b.len() { alphabet[(v >> shift & 63) as usize] } else { b'=' }); }
    }
    assert!(base64(encoded,&AtomicBool::new(false)).is_some());
    t.feed(b"pre\x1b]1337;File=inline=1;width=50%;height=7px;preserveAspectRatio=0:");
    for bytes in valid.chunks(3) { t.feed(bytes); }
    t.feed(b"\x07post");
    let img = t.visible_images().next().unwrap();
    assert_eq!((img.row,img.column,img.pixels),(0,3,[48,7]));
    assert_eq!(t.row_text(1).0.trim_end(),"post");
    assert_eq!(scaled([20,10],[Some(100),Some(25)],true),[50,25]);
    assert_eq!(dimension("3",8,80),Some(24));
}

#[test]
fn image_anchors_scroll_survive_resize_and_disappear_on_overwrite_clear_or_eviction() {
    let mut t = terminal();
    t.feed(b"\x1bP0;1q!9~\x1b\\");
    t.resize(Size::new(16,4));
    assert_eq!(t.visible_images().next().unwrap().pixels,[9,6]);
    t.feed(b"\x1b[Hx");
    assert_eq!(t.visible_images().count(),1);
    t.feed(b"y");
    assert_eq!(t.image_memory(),0);
    t.feed(b"\x1bPq~\x1b\\\x1b[?1049h\x1bPq!3~\x1b\\\x1b[2J\x1b[?1049l");
    assert_eq!(t.visible_images().next().unwrap().pixels,[1,6]);
    t.feed(b"\n\n\n");
    t.scroll(Scroll::Top);
    assert_eq!(t.visible_images().count(),1);
    t.feed(b"\n\n\n");
    assert_eq!(t.image_memory(),0);
    t.feed(b"\x1bPq~\x1b\\\x1bc");
    assert_eq!(t.image_memory(),0);
}

#[test]
fn decoded_memory_evicts_the_oldest_image() {
    let mut t = terminal();
    t.feed(b"\x1b_Ga=T,i=1,f=24,s=1,v=1;AQID\x1b\\");
    t.graphics.cap = t.image_memory() + 8;
    t.feed(b"\x1b_Ga=T,i=2,f=24,s=1,v=1;BAUG\x1b\\");
    assert!(t.image_memory() <= t.graphics.cap);
    assert_eq!(t.visible_images().count(),1);
    assert_eq!(t.visible_images().next().unwrap().bitmap.rgba,[4,5,6,255]);
}

#[test]
fn shared_output_places_each_decoded_image_before_feeding_its_tail() {
    let shared = crate::FairMutex::new(terminal());
    let mut decodes = 0;
    let input = b"A\x1bPq~\x1b\\B\x1bPq~\x1b\\C";
    Terminal::feed_shared_with(&shared,input,|_,_| {},|job| {
        let term = shared.lock();
        assert_eq!(term.visible_images().count(), decodes);
        assert!(!term.debug_dump().contains("ABC"));
        decodes += 1;
        Some(job.decode(&AtomicBool::new(false)))
    });
    let term = shared.lock();
    assert_eq!(decodes, 2);
    let placements: Vec<_> = term.visible_images().map(|p| (p.row,p.column)).collect();
    assert_eq!(placements, [(0,1),(1,1)]);
    assert!(term.debug_dump().contains('C'));
    drop(term);
    Terminal::feed_shared_with(&shared,b"\x1bPq~\x1b\\tail",|_,_| {},|_| None);
    assert_eq!(shared.lock().visible_images().count(), 2);
    assert!(shared.lock().debug_dump().contains("tail"));
}

#[test]
fn anonymous_apc_errors_are_silent_except_for_queries() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let output = events.clone();
    let mut term = Terminal::new(Size::new(4,4),Options::default(),Arc::new(move |e| if let VtEvent::Write(b) = e { output.lock().unwrap().push(b); }));
    term.feed(b"\x1b_Gf=99;AA==\x1b\\\x1b_Ga=q,f=99,q=2;AA==\x1b\\");
    assert!(events.lock().unwrap().is_empty());
    term.feed(b"\x1b_Ga=q,f=99;AA==\x1b\\\x1b_GI=9,f=99;AA==\x1b\\");
    let replies = events.lock().unwrap();
    assert_eq!(replies.len(), 2);
    assert!(replies[1].starts_with(b"\x1b_GI=9;"));
}

#[test]
fn image_ids_survive_screen_switches_and_placements_stay_on_their_screen() {
    let mut t = terminal();
    t.feed(b"\x1b_Ga=t,i=5,f=24,s=1,v=1;AQID\x1b\\\x1b[?1049h\x1b_Ga=p,i=5\x1b\\");
    assert_eq!(t.visible_images().count(), 1);
    t.feed(b"\x1b[?1049l");
    assert_eq!(t.visible_images().count(), 0);
    t.feed(b"\x1b_Ga=p,i=5\x1b\\");
    assert_eq!(t.visible_images().next().unwrap().bitmap.rgba, [1,2,3,255]);
}

#[test]
fn reducing_history_removes_images_anchored_in_trimmed_lines() {
    let mut t = terminal();
    t.feed(b"\x1bPq~\x1b\\\n\n\n");
    assert!(t.image_memory() > 0);
    t.set_options(Options {scrollback:0,..Default::default()});
    assert_eq!(t.image_memory(),0);
}

#[test]
fn image_file_requests_without_a_local_child_never_read_or_remove() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let output = events.clone();
    let mut t = Terminal::new(Size::new(80, 8), Options::default(), Arc::new(move |event| {
        if let VtEvent::Write(bytes) = event { output.lock().unwrap().push(bytes); }
    }));
    t.graphics_file = Some(|_, _, _| Ok(vec![1, 2, 3]));
    let shared = crate::FairMutex::new(t);
    for medium in ["f", "t"] {
        let data = format!("\x1b]7;file://remote/tmp\x07\x1b_Ga=q,i=7,t={medium},f=24,s=1,v=1;L3Rlc3Q=\x1b\\");
        Terminal::feed_shared(&shared, data.as_bytes(), |_, _| {});
        assert_eq!(events.lock().unwrap().pop().unwrap(), b"\x1b_Gi=7;EBADF:invalid image file\x1b\\");
    }
}

#[test]
fn placeholder_offset_outside_smaller_cell_is_hidden() {
    let mut t = terminal();
    t.feed(b"\x1b_Ga=T,U=1,f=24,s=1,v=1,i=42,c=1,r=1,X=7;AQID\x1b\\");
    t.feed("\x1b[38;2;0;0;42m\u{10eeee}\u{305}\u{305}".as_bytes());
    assert_eq!(t.visible_images().count(), 1);
    t.set_cell_pixels(4,8);
    assert_eq!(t.visible_images().count(), 0);
    t.set_cell_pixels(8,16);
    assert_eq!(t.visible_images().count(), 1);
}

#[test]
fn tiny_sources_and_repeated_placements_have_object_limits() {
    let mut t = terminal();
    for i in 1..=1025 {
        t.feed(format!("\x1b_Ga=t,f=24,s=1,v=1,i={i};AQID\x1b\\").as_bytes());
    }
    assert_eq!(t.graphics.sources.len(), 1024);
    for _ in 0..1025 { t.feed(b"\x1b_Ga=p,i=1025,C=1\x1b\\"); }
    assert_eq!(t.graphics.screens[0].placements.len(), 1024);
    assert!(t.graphics.screens[0].placements[0].written.is_empty());
    for i in 1..=257 { t.feed(format!("\x1b_Ga=p,U=1,i=1025,p={i},c=1,r=1\x1b\\").as_bytes()); }
    assert_eq!(t.graphics.sources.back().unwrap().virtuals.len(), 256);
}

#[test]
fn rejected_placement_does_not_scroll_or_report_success() {
    let mut t = terminal();
    t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=1,r=99999,c=1;AQID\x1b\\");
    assert_eq!(t.history(), 0);
    t.graphics.cap = t.image_memory();
    let f = fields(b"a=p,i=1", ',').unwrap();
    assert!(t.apply_apc(&f, Err(""), t.term.grid().cursor.point, false, 1).is_err());
}

#[test]
fn replayed_file_request_cannot_be_completed_by_live_bytes() {
    for (first, last) in [
        (b"\x1b_Ga=q,i=1,t=f,f=24,s=1,v=1,m=1;L3Rl\x1b\\".as_slice(), b"\x1b_Gm=0;c3Q=\x1b\\".as_slice()),
        (b"\x1b_Ga=q,i=1,t=f,f=24,s=1,v=1;L3Rl", b"c3Q=\x1b\\"),
        (b"\x1b_", b"Ga=q,i=1,t=f,f=24,s=1,v=1;L3Rlc3Q=\x1b\\"),
    ] {
        let mut t = terminal();
        t.image_file_transfer = crate::image_file::ImageFileTransfer::Always;
        t.graphics_file = Some(|_,_,_| Ok(vec![1,2,3]));
        t.feed_replay(first);
        let shared = crate::FairMutex::new(t);
        Terminal::feed_shared_with(&shared,last,|_,_| {},|job| {
            assert!(job.reader.is_none());
            None
        });
    }
}

#[test]
fn decoding_cannot_place_an_image_after_resize_or_reconfiguration() {
    for resize in [false, true] {
        let shared = crate::FairMutex::new(terminal());
        Terminal::feed_shared_with(&shared,b"\x1b_Ga=T,f=24,s=1,v=1,i=1,C=1;AQID\x1b\\",|_,_| {},|job| {
            let mut t = shared.lock();
            if resize { t.resize(Size::new(6,2)); }
            else { t.configure_images(false,0); t.configure_images(true,1); }
            Some(job.decode(&AtomicBool::new(false)))
        });
        assert_eq!(shared.lock().image_memory(), 0);
    }
}

#[test]
fn failed_combined_replacement_preserves_visible_image() {
    let mut t = terminal();
    t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=7,C=1;AQID\x1b\\");
    let key = t.visible_images().next().unwrap().key;
    let memory = t.image_memory();
    let cursor = t.cursor();
    for options in ["r=4097,c=1", "C=1,c=4096,r=4096", "x=1", "U=1,X=8", "C=1"] {
        if options == "C=1" { t.graphics.cap = memory - 1; }
        let f = fields(format!("a=T,i=7,{options}").as_bytes(), ',').unwrap();
        let data = Bitmap { source_size: [1,1], size: [1,1], rgba: vec![4,5,6,255] };
        assert!(t.apply_apc(&f, Ok(data), t.term.grid().cursor.point, false, 1).is_err());
        let img = t.visible_images().next().unwrap();
        assert_eq!(img.key, key);
        assert_eq!(img.bitmap.rgba, [1,2,3,255]);
        assert_eq!(t.image_memory(), memory);
        assert_eq!(t.cursor(), cursor);
    }
}

#[test]
fn resize_during_image_query_returns_single_failure() {
    for mode in ["resize","timeout","quiet","session"] {
        let writes = Arc::new(Mutex::new(Vec::new()));
        let output = writes.clone();
        let shared = crate::FairMutex::new(Terminal::new(Size::new(8,4),Options::default(),Arc::new(move |event| {
            if let VtEvent::Write(bytes) = event { output.lock().unwrap().push(bytes); }
        })));
        let quiet = if mode == "quiet" { 2 } else { 1 };
        let request = format!("\x1b_Ga=q,f=24,s=1,v=1,I=5,p=3,q={quiet};AQID\x1b\\");
        Terminal::feed_shared_with(&shared,request.as_bytes(),|_,_| {},|job| {
            if mode == "timeout" { return None; }
            let mut t = shared.lock();
            if mode == "session" {
                let sink = t.listener.sink.clone();
                *t = t.next_session(Options::default(),sink,None);
            } else { t.resize(Size::new(9,4)); }
            Some(job.decode(&AtomicBool::new(false)))
        });
        let replies = writes.lock().unwrap();
        assert_eq!(replies.len(), usize::from(matches!(mode,"resize"|"timeout")), "{mode}");
        if let Some(reply) = replies.first() {
            assert!(reply.starts_with(b"\x1b_GI=5,p=3;E"));
            assert!(reply.ends_with(b"\x1b\\"));
        }
        assert_eq!(shared.lock().image_memory(), 0);
    }
}

#[test]
fn overwrite_skips_persistent_and_off_row_images_and_refreshes_after_mutation() {
    let mut t = terminal();
    t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=7,C=1;AQID\x1b\\");
    for id in 1..=16 { t.feed(format!("\x1b_Ga=p,i=7,p={id},C=1\x1b\\").as_bytes()); }
    t.feed(b"abcdef");
    assert!(t.graphics.screens[0].overwrite_visits <= 17);
    t.feed(b"\r\x1bPq~\x1b\\\x1b[H");
    assert_eq!(t.visible_images().count(),18);
    t.feed("界".as_bytes());
    assert_eq!(t.visible_images().count(),17);
    t.feed(b"\r\x1bPq~\x1b\\\x1b[H\x1b[2Gx");
    assert_eq!(t.visible_images().count(),18);
    t.feed(b"\x1b_Ga=d,d=I,i=7\x1b\\\x1b[H\x1b[L\x1b[2;1Hx");
    assert_eq!(t.visible_images().count(),0);
    t.feed(b"\x1b[H\x1bPq~\x1b\\\x1b[?1049h\x1b[Hx\x1b[?1049l");
    t.resize(Size::new(16,5));
    t.feed(b"\x1b[Hx");
    assert_eq!(t.visible_images().count(),0);
}

#[test]
fn plain_bells_and_links_use_a_single_diagnostic_chunk() {
    let shared = crate::FairMutex::new(terminal());
    let mut data = vec![7; 8188];
    data.extend_from_slice(b"\x1b[0m\x1b]8;;uri\x1b\\x\x1b]8;;\x07");
    let mut calls = 0;
    Terminal::feed_shared_with(&shared,&data,|chunk,_| {
        calls += 1;
        assert_eq!(chunk.len(), data.len());
    }, |_| panic!());
    assert_eq!(calls, 1);
    let input = b"\x1b]2;name\x07\x1b_Ga=T,f=24,s=1,v=1,i=10,C=1;AQID\x1b\\end";
    for cut in 0..=input.len() {
        let term = crate::FairMutex::new(terminal());
        let mut bytes = Vec::new();
        let mut decoded = 0;
        for chunk in [&input[..cut],&input[cut..]] {
            Terminal::feed_shared_with(&term,chunk,|part,_| bytes.extend_from_slice(part),|job| {
                decoded += 1;
                assert!(!term.lock().screen_text().contains("end"));
                Some(job.decode(&AtomicBool::new(false)))
            });
        }
        assert_eq!(decoded, 1);
        assert_eq!(bytes, input);
        assert!(term.lock().screen_text().contains("end"));
    }
}

#[test]
fn animation_stops_at_the_first_visible_tile_and_resumes_after_scrolling() {
    use std::time::{Duration,Instant};
    let mut t = terminal();
    t.feed(b"\x1b_Ga=T,U=1,f=24,s=1,v=1,i=42,c=1,r=1;AQID\x1b\\\x1b_Ga=f,f=24,s=1,v=1,i=42,z=30;BwgJ\x1b\\\x1b_Ga=a,i=42,r=1,z=30,s=3\x1b\\");
    t.feed("\x1b[38;2;0;0;42m\u{10eeee}\u{305}\u{305}\u{10eeee}\u{305}\u{305}".as_bytes());
    let now = Instant::now();
    VISITED_TILES.with(|n| n.set(0));
    assert_eq!(t.animate_images(now),Some(now+Duration::from_millis(30)));
    assert_eq!(VISITED_TILES.with(|n| n.get()),1);
    t.animate_images(now+Duration::from_millis(30));
    assert_eq!(t.visible_images().map(|img| img.bitmap.rgba[0]).collect::<Vec<_>>(),[7,7]);
    t.feed(b"\r\n\r\n\r\n\r\n");
    assert_eq!(t.animate_images(now+Duration::from_secs(1)),None);
    t.scroll(Scroll::Top);
    assert_eq!(t.animate_images(now+Duration::from_secs(2)),Some(now+Duration::from_millis(2030)));
}

#[test]
fn owned_frame_editing_and_composing_distinct_frames_reuses_the_destination_canvas() {
    let mut t = terminal();
    t.feed(b"\x1b_Ga=T,f=24,s=2,v=1,i=9,C=1;AQIDBAUG\x1b\\");
    t.feed(b"\x1b_Ga=f,f=24,s=1,v=1,i=9,c=1;BwgJ\x1b\\");
    let ptr = t.visible_images().next().unwrap().bitmap.rgba.as_ptr();
    for command in ["a=c,c=1,r=2,i=9,X=1,w=1,h=1","a=f,i=9,r=1,x=1,f=24,s=1,v=1;BwgJ"] {
        let key = t.visible_images().next().unwrap().key;
        t.feed(format!("\x1b_G{command}\x1b\\").as_bytes());
        let img = t.visible_images().next().unwrap();
        assert_ne!(img.key,key);
        assert_eq!(img.bitmap.rgba.as_ptr(),ptr);
    }
    let img = t.visible_images().next().unwrap();
    assert_eq!(img.bitmap.rgba, [4,5,6,255,7,8,9,255]);
    let key = img.key;
    t.feed(b"\x1b_Ga=c,c=1,r=2,i=9,x=1,w=2,h=1\x1b\\");
    let img = t.visible_images().next().unwrap();
    assert_eq!(img.key,key);
    assert_eq!(img.bitmap.rgba, [4,5,6,255,7,8,9,255]);
}
