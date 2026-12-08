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
