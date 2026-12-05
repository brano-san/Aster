use super::*;
use crate::session::RawOutput;

#[test]
fn subscriptions_skip_old_output_preserve_utf8_and_bound_rate_and_bytes() {
    let raw = RawOutput::default();
    raw.append(b"old");
    let sources = [(9, raw.reader().0)].into_iter().collect();
    let mut stream = Stream::subscribe(&sources);
    let now = Instant::now();
    raw.append(&[0xe2, 0x82]);
    stream.poll(&sources, now, |_, _, _| panic!());
    raw.append(&[0xac]);
    stream.poll(&sources, now, |pane, text, dropped| { assert_eq!((pane, text, dropped), (9, "€", 0)); true });
    for _ in 1..20 {
        raw.append(b"x");
        stream.poll(&sources, now, |_, text, _| { assert_eq!(text, "x"); true });
    }
    raw.append(b"excess");
    stream.poll(&sources, now, |_, _, _| panic!());
    raw.append(&vec![b'a'; LIMIT + 4]);
    stream.poll(&sources, now + Duration::from_secs(1), |_, text, dropped| { assert_eq!((text.len(), dropped), (LIMIT, 10)); true });
    assert_eq!(stream.sent.len(), 1);
}
