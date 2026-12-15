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

#[test]
fn download_policy_matches_across_platforms() {
    for status in [None, Some(206), Some(302), Some(404)] {
        assert_eq!(check_response(status).unwrap_err().code, status.map_or(-1, i64::from));
    }
    check_response(Some(200)).unwrap();
    let mut output = Vec::new();
    let mut progress = |_, _| true;
    let huge = (256 << 20) + 1;
    assert_eq!(Download::begin(&mut output, &mut progress, Some(huge)).err().unwrap().code, TOO_LARGE);
    let mut transfer = Download::begin(&mut output, &mut progress, None).unwrap();
    transfer.received = huge - 1;
    assert_eq!(transfer.chunk(b"x", None).unwrap_err().code, TOO_LARGE);
    assert!(output.is_empty());
}

#[test]
fn cancel_stalled_download_releases_next_window_check() {
    let cancelled = std::cell::Cell::new(false);
    let mut pending = |_, _| !cancelled.get();
    let mut output = Vec::new();
    let mut first = Download::begin(&mut output, &mut pending, None).unwrap();
    first.chunk(b"a", None).unwrap();
    cancelled.set(true);
    let (_tx, stalled) = std::sync::mpsc::channel::<()>();
    let mut polls = 0;
    let err = first.wait(&stalled, || { polls += 1; assert_eq!(polls, 1); Ok(()) }).unwrap_err();
    assert_eq!(err.code, CANCELLED);
    assert_eq!(first.finish(None).unwrap_err().code, CANCELLED);
    cancelled.set(false);
    let mut next = Download::begin(&mut output, &mut pending, Some(1)).unwrap();
    next.chunk(b"b", None).unwrap();
    next.finish(None).unwrap();
    assert_eq!(output, b"ab");
}
