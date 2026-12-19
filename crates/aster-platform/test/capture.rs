use super::*;

#[test]
fn bottom_up_pixels_are_saved_in_display_order_without_alpha() {
    let png = bottom_up_rgba(1, 2, &[4, 5, 6, 255, 1, 2, 3, 0]);
    assert_eq!(&png[48..56], &[0, 1, 2, 3, 0, 4, 5, 6]);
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
fn encoded_idat_stays_in_output() {
    thread_local! {
        static BODY: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
    }
    let mut copied = 0;
    for len in [65534, 65535, 65536, 2160 * (3840 * 3 + 1)] {
        let raw: Vec<u8> = (0..len).map(|i| i as u8).collect();
        let png = rgb_rows(3840, 2160, &raw, |body| {
            if body.starts_with(b"IDAT") { BODY.set((body.as_ptr() as usize, body.len())); }
            if body.len() < 100000 { crc32fast::hash(body) } else { 0 }
        });
        let (address, size) = BODY.get();
        let extra = if address == png[37..].as_ptr() as usize { 0 } else { size * size_of::<u8>() };
        eprintln!("capture_raw={len} extra_idat_bytes={extra}");
        copied += extra;
        let mut at = 43;
        for (i, block) in raw.chunks(65535).enumerate() {
            assert_eq!(png[at], u8::from((i + 1) * 65535 >= len));
            let n = u16::from_le_bytes([png[at + 1], png[at + 2]]);
            assert_eq!(n as usize, block.len());
            assert_eq!(&png[at + 3..at + 5], &(!n).to_le_bytes());
            assert_eq!(&png[at + 5..at + 5 + block.len()], block);
            at += block.len() + 5;
        }
        assert_eq!(at + 20, png.len());
        if len <= 65536 {
            assert_eq!(&png[at + 4..at + 8], &crc32fast::hash(&png[37..at + 4]).to_be_bytes());
        }
    }
    assert_eq!(copied, 0);
}
