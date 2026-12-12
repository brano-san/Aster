use super::*;

#[test]
fn deadline_flushes_only_the_latest_pending_frame() {
    let (capture, ready) = Capture::queue();
    capture.submit(1, 1, vec![1; 4]);
    capture.submit(2, 1, vec![2; 8]);
    let mut frames = Vec::new();
    write_frames(capture.pending.clone(), ready, Duration::ZERO, |frame| {
        assert!(capture.pending.try_lock().is_ok());
        frames.push((frame.width, frame.height, frame.pixels));
    });
    assert_eq!(frames, [(2, 1, vec![2; 8])]);
}
