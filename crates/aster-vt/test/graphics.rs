use super::*;
use crate::{Options, Scroll, Size, Terminal};
use std::sync::{Arc, Mutex};

fn terminal() -> Terminal {
    let mut term = Terminal::new(Size::new(12,4),Options { scrollback: 2, ..Default::default() },Arc::new(|_| {}));
    term.set_cell_pixels(8,16);
    term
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
