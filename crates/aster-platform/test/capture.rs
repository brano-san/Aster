use super::*;

fn decoded(bytes: &[u8]) -> Vec<u8> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
    let mut data = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut data).unwrap();
    data
}

#[test]
fn bottom_up_pixels_are_saved_in_display_order_without_alpha() {
    let png = bottom_up_rgba(1, 2, &[4, 5, 6, 255, 1, 2, 3, 0]);
    assert_eq!(decoded(&png), [1, 2, 3, 4, 5, 6]);
    assert!(png.ends_with(b"IEND\xaeB\x60\x82"));
    assert_eq!(bottom_up_rgba(0, 0, &[]), bottom_up_rgba(1, 1, &[0; 4]));
    assert_eq!(bottom_up_rgba(0, u32::MAX, &[]), bottom_up_rgba(1, 1, &[0; 4]));
    assert!(bottom_up_rgba(2, 3, &[0; 4]).is_empty());
}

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

#[test]
fn a_write_in_progress_never_blocks_the_last_submission() {
    let (capture, ready) = Capture::queue();
    capture.submit(1, 1, vec![1; 4]);
    let pending = capture.pending.clone();
    let mut capture = Some(capture);
    let mut written = Vec::new();
    write_frames(pending, ready, Duration::from_secs(5), |frame| {
        written.push(frame.pixels[0]);
        if let Some(capture) = capture.take() {
            capture.submit(1, 1, vec![2; 4]);
            capture.submit(1, 1, vec![3; 4]);
        }
    });
    assert_eq!(written, [1, 3]);
}

#[test]
fn capture_recognizes_shortcut_editing_keys() {
    assert!(matches!(capture_key("Insert"), Event::Key { key: Key::Insert, mods: Mods::NONE, pressed: true }));
    assert!(matches!(capture_key("Shift+Delete"), Event::Key { key: Key::Delete, mods: Mods { shift: true, .. }, pressed: true }));
}

#[test]
fn capture_can_hold_move_and_release_a_pane_drag() {
    assert_eq!(steps("Down@10,15;Move@40,45;Up@80,85")[0], vec![
        Event::MouseMove { x: 10.0, y: 15.0 },
        Event::MouseDown { x: 10.0, y: 15.0, button: MouseButton::Left, clicks: 1 },
        Event::MouseMove { x: 40.0, y: 45.0 },
        Event::MouseUp { x: 80.0, y: 85.0, button: MouseButton::Left },
    ]);
}

#[test]
fn capture_waits_before_first_action_on_both_platforms() {
    let batches = steps("Wait;Ctrl+,;Wait;Wait;'Wait;Insert;RightClick@20,40");
    assert_eq!(batches.len(), 4);
    assert!(batches[0].is_empty() && batches[2].is_empty());
    assert_eq!(batches[1], [capture_key("Ctrl+,")]);
    assert_eq!(&batches[3][..4], &[Event::Char('W'), Event::Char('a'), Event::Char('i'), Event::Char('t')]);
    assert_eq!(batches[3][4], capture_key("Insert"));
    assert!(matches!(batches[3][6], Event::MouseDown { button: MouseButton::Right, clicks: 1, .. }));
}

#[test]
fn rgb_rows_require_complete_pixels_and_report_finish_errors() {
    let raw = [0, 1, 2, 3, 0, 4, 5, 6];
    assert_eq!(decoded(&encode(1, 2, Rows::Rgb(&raw)).unwrap()), [1, 2, 3, 4, 5, 6]);
    assert_eq!(encode(1, 2, Rows::Rgb(&raw[..7])).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
    assert!(write_png(Vec::new(), 1, 2, Rows::Rgb(&raw[..4])).is_err());
    let mut truncated = [0; 45];
    assert!(write_png(truncated.as_mut_slice(), 1, 2, Rows::Rgb(&raw)).is_err());
}
