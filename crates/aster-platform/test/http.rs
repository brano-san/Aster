use super::*;
use std::io::Write;

#[test]
fn over_limit_and_cancelled_chunks_never_reach_the_sink() {
    let mut body = Body::new(5);
    let error = body.receive(&mut |_, _| true, |out, progress| {
        let mut transfer = Download::begin(out, progress, None)?;
        transfer.chunk(b"abcd", None)?;
        transfer.chunk(b"ef", None)
    }).unwrap_err();
    assert_eq!(error.code, TOO_LARGE);
    assert!(body.write_all(b"ef").is_err());
    assert_eq!(body.bytes, b"abcd");
    body.write_all(b"e").unwrap();
    assert_eq!(body.bytes.capacity(), 5);
    let mut output = Vec::new();
    let mut accept = |n, _| n == 0;
    let mut transfer = Download::begin(&mut output, &mut accept, None).unwrap();
    assert_eq!(transfer.chunk(b"x", None).unwrap_err().code, CANCELLED);
    assert!(output.is_empty());
}

#[test]
fn missing_short_conflicting_and_late_lengths() {
    let mut accept = |_, _| true;
    for (initial, late, valid) in [(None, None, true), (None, Some(2), true), (None, Some(1), false), (Some(3), None, false), (Some(2), Some(3), false)] {
        let mut output = Vec::new();
        let mut transfer = Download::begin(&mut output, &mut accept, initial).unwrap();
        transfer.chunk(b"ab", None).unwrap();
        assert_eq!(transfer.finish(late).is_ok(), valid);
    }
    let mut output = Vec::new();
    let mut transfer = Download::begin(&mut output, &mut accept, None).unwrap();
    assert!(transfer.chunk(b"ab", Some(1)).is_err());
    assert!(output.is_empty());
}
