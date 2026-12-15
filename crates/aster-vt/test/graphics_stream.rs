use super::*;

#[derive(Debug, PartialEq)]
enum Seen { Text(Vec<u8>), Image(u8, Vec<u8>, Vec<u8>), Query(u8), Control(crate::multiplexer::Event) }

fn parts(chunks: &[&[u8]]) -> Vec<Seen> {
    let mut stream = Stream::default();
    let mut seen = Vec::new();
    for chunk in chunks {
        stream.feed(chunk, true, true, |part| match part {
            Part::Text(text) => match seen.last_mut() {
                Some(Seen::Text(last)) => last.extend_from_slice(text),
                _ => seen.push(Seen::Text(text.to_vec())),
            },
            Part::Image(kind, prefix, data) => seen.push(Seen::Image(kind as u8, prefix.to_vec(), data)),
            Part::Start(..) | Part::CancelApc => {},
            Part::Query(kind) => seen.push(Seen::Query(kind)),
            Part::Control(event) => seen.push(Seen::Control(event)),
        });
    }
    seen
}

#[test]
fn whole_chunks_split_text_and_graphics_like_single_bytes() {
    let inputs: [&[u8]; 8] = [
        b"\x1b[01;34mdir\x1b[0m  \x1b[38;5;208mwarn\x1b[0m\r\n\x1b]0;title\x07tail",
        b"a\x1b]1337;File=inline=1:AAAA\x07b\x1b]1337;Fil\x1b[1mc",
        b"x\x1b_Gf=24;AAAA\x1b\\y\x1b_\x1b[0m",
        b"\x1b[?1;1S\x1b[?2;1S\x1b[?1;2S\x1b[?3;1Sz",
        b"\x1bPq#0;2;0;0;0#0~~\x1b\\after\x1bP1;2|x\x1b\\\x1bP$q\x1b\\",
        b"\x1b\x1b[0m\x1b\x1b_Gx\x1b\\\x1b",
        b"\x1b]1337;File=\x1b\\plain\x1b]",
        b"\x1bP1000p%begin 1 2 1\r\n%end 1 2 1\r\n%exit\r\nback",
    ];
    for input in inputs {
        let bytes: Vec<&[u8]> = input.chunks(1).collect();
        assert_eq!(parts(&[input]), parts(&bytes), "{:?}", String::from_utf8_lossy(input));
        let (a, b) = input.split_at(input.len() / 2);
        assert_eq!(parts(&[a, b]), parts(&bytes), "{:?}", String::from_utf8_lossy(input));
    }
}

#[test]
fn plain_text_stops_only_at_escapes_that_may_start_graphics() {
    assert_eq!(plain_text_len(b"ab\x1b[0mcd\x1b]0;t\x07"), 14);
    assert_eq!(plain_text_len(b"ab\x1b[0mcd\x1b_G"), 8);
    assert_eq!(plain_text_len(b"ab\x1b[?1;1S"), 2);
    assert_eq!(plain_text_len(b"ab\x1b[?1;2Sx"), 10);
    assert_eq!(plain_text_len(b"ab\x1bPq"), 2);
    assert_eq!(plain_text_len(b"ab\x1b[?1"), 2);
    assert_eq!(plain_text_len(b"ab\x1b"), 2);
    assert_eq!(plain_text_len(b"ab\x1b]1337;File="), 2);
}

#[test]
fn dropped_payload_releases_capacity_before_the_terminator() {
    let mut s = Stream::default();
    s.feed(b"\x1b_G", true, true, |part| assert!(matches!(part,Part::Start(..))));
    for _ in 0..LIMIT / 8192 { s.feed(&[b'a';8192], true, true, |_| panic!()); }
    assert!(s.data.capacity() >= LIMIT);
    s.feed(b"!", true, true, |part| assert!(matches!(part,Part::CancelApc)));
    assert_eq!(s.data.capacity(), 0);
    let mut tail = Vec::new();
    s.feed(b"hidden\x1b\\visible", true, true, |part| match part {
        Part::Text(text) => tail.extend_from_slice(text),
        _ => panic!(),
    });
    assert_eq!(tail, b"visible");
}

#[test]
fn disabling_images_discards_unfinished_data_until_the_split_terminator() {
    let mut t = crate::Terminal::new(crate::Size::new(20,3), Default::default(), std::sync::Arc::new(|_| {}));
    t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=42;AQ");
    t.configure_images(false,0);
    assert_eq!(t.graphics_stream.data.capacity(), 0);
    t.configure_images(true,1);
    t.feed(b"ID\x1b");
    t.feed(b"\\visible");
    assert_eq!(t.image_memory(), 0);
    assert_eq!(t.screen_text().trim(), "visible");
}

#[test]
fn round1_apc_cancel_releases_both_buffers_before_a_new_transfer() {
    for cancel in [b"\x18".as_slice(),b"\x1a",b"\x1bX",b""] {
        let mut t = crate::Terminal::new(crate::Size::new(20,3), Default::default(), std::sync::Arc::new(|_| {}));
        t.set_cell_pixels(8,16);
        t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=7,m=1;AQ\x1b\\");
        assert!(t.graphics.partial.is_some());
        t.feed(b"\x1b_Gm=0;bad");
        if cancel.is_empty() {
            t.graphics_stream.data.resize(LIMIT, b'A');
            t.feed(b"x");
        } else { t.feed(cancel); }
        assert_eq!(t.graphics_stream.data.capacity(),0);
        assert!(t.graphics.partial.is_none());
        if cancel.is_empty() {
            t.feed(b"hidden\x1b");
            t.feed(b"\\");
            assert!(!t.screen_text().contains("hidden"));
        }
        t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=8,C=1;BAUG\x1b\\");
        assert_eq!(t.visible_images().next().unwrap().bitmap.rgba,[4,5,6,255]);
        t.feed(b"\x1b_Ga=d,d=I,i=8\x1b\\");
        assert_eq!(t.image_memory(),0);
    }
}

#[test]
fn round1_classification_is_shared_across_the_protected_boundary() {
    for chunk in [b"ascii".as_slice(),b"\x1b[31mred\x1b[0m",b"\x1b]8;;uri\x1b\\x\x1b]8;;\x07"] {
        let mut bytes = chunk.repeat(8192/chunk.len());
        bytes.resize(8192,b'x');
        let term = crate::FairMutex::new(crate::Terminal::new(crate::Size::new(80,24),Default::default(),std::sync::Arc::new(|_| {})));
        let mut diagnostic = Vec::new();
        CLASSIFIED.set(0);
        crate::Terminal::feed_shared(&term,&bytes,|p,_| diagnostic.extend_from_slice(p));
        assert_eq!(diagnostic,bytes);
        assert_eq!(CLASSIFIED.get(),bytes.len());
        for cut in 0..=chunk.len() {
            let mut s = Stream::default();
            let mut out = Vec::new();
            assert_eq!(s.next_image_boundary(chunk,false),chunk.len());
            for part in [&chunk[..cut],&chunk[cut..]] {
                s.feed(part,true,true,|part| match part {
                    Part::Text(text) => out.extend_from_slice(text),
                    _ => panic!(),
                });
            }
            assert_eq!(out,chunk);
            s.feed(b"\x1b_Ga=q;AQID\x1b\\",true,true,|part| assert!(matches!(part,Part::Start(Kind::Apc,..) | Part::Image(Kind::Apc,..))));
        }
    }
}

#[test]
fn multipart_resident_bytes() {
    let mut t = crate::Terminal::new(crate::Size::new(20,3), Default::default(), std::sync::Arc::new(|_| {}));
    t.configure_images(true,2);
    let bytes = |t:&crate::Terminal| t.graphics_stream.data.capacity()+t.graphics.partial.as_ref().map_or(0,|(_,v)| v.capacity());
    t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=7,m=1;");
    t.feed(&vec![b'A';40*1024*1024]);
    t.feed(b"\x1b\\\x1b_Gm=0;");
    t.feed(&vec![b'A';16*1024*1024]);
    assert_eq!(bytes(&t),0);
    t.feed(b"\x1b\\\x1b_Gm=1;AQ\x1b\\");
    assert!(bytes(&t)>0);
    t.configure_images(true,1);
    assert_eq!(bytes(&t),0);
    t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=8,m=1;A\x1b\\\x1b_Gm=1;Q\x1b\\\x1b_Gm=1;ID\x1b\\\x1b_G\x1b\\");
    assert!(t.image_memory()>0);
    assert_eq!(bytes(&t),0);
}

#[test]
fn interleaved_images_do_not_depend_on_apc_chunk_sizes() {
    for split in [true,false] {
        let mut t = crate::Terminal::new(crate::Size::new(20,3),Default::default(),std::sync::Arc::new(|_| {}));
        t.set_cell_pixels(8,16);
        let len = 25*1024*1024;
        let data = vec![b'A';len+4];
        t.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=7,m=1;");
        if split { t.feed(&data[..len]); t.feed(&data[len..]); } else { t.feed(&data); }
        t.feed(b"\x1b\\\x1bPq~");
        assert!(t.graphics_stream.data.capacity()+t.graphics.partial.as_ref().unwrap().1.capacity()<=LIMIT);
        t.feed(b"\x1b\\");
        assert_eq!(t.visible_images().count(),1);
        t.feed(b"\x1b_Gm=1;AQID\x1b\\");
        let body = &t.graphics.partial.as_ref().unwrap().1;
        assert_eq!(body.len(),len+8);
        assert!(body.ends_with(b"AQID"));
    }
}
