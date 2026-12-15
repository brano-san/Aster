use super::*;

fn dib(header: usize, width: i32, height: i32, bpp: u32, compression: u32) -> Vec<u8> {
    let mut bytes = vec![0; header];
    for (offset, value) in [(0, header as u32), (4, width as u32), (8, height as u32), (12, bpp << 16 | 1), (16, compression)] {
        bytes[offset..offset+4].copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

#[test]
fn dib_rows_obey_orientation_padding_and_opaque_rgb() {
    let mut bytes = dib(40, 1, 2, 24, 0);
    bytes.extend([255,0,0,0, 0,0,255,0]);
    assert_eq!(dib_rgba(&bytes).unwrap(), (1, 2, vec![255,0,0,255, 0,0,255,255]));
    validate_png(&png_from_dib(&bytes).unwrap()).unwrap();
    let mut bytes = dib(40, 1, -2, 32, 0);
    bytes.extend([255,0,0,0, 0,0,255,17]);
    assert_eq!(dib_rgba(&bytes).unwrap().2, [0,0,255,255, 255,0,0,255]);
    assert!(dib_rgba(&bytes[..43]).is_err());
    assert!(dib_rgba(&dib(40, i32::MAX, i32::MIN, 32, 0)).is_err());
}

#[test]
fn dib_bitfields_use_external_masks_or_embedded_color_and_alpha_masks() {
    let masks = [0x3ffu32, 0xffc00, 0x3ff00000, 0xc0000000];
    for header in [40, 124] {
        let mut bytes = dib(header, 1, 1, 32, 3);
        if header == 40 { bytes.resize(52, 0); }
        for (i, mask) in masks[..if header == 40 { 3 } else { 4 }].iter().enumerate() { bytes[40+i*4..44+i*4].copy_from_slice(&mask.to_le_bytes()); }
        bytes.extend((0x80000000u32 | 512 << 10 | 1023).to_le_bytes());
        assert_eq!(dib_rgba(&bytes).unwrap().2, [255,128,0,if header == 40 { 255 } else { 170 }]);
    }
}

#[test]
fn image_names_reserve_exclusively_and_cleanup_only_aged_generated_names() {
    let time = UNIX_EPOCH + Duration::from_secs(123);
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("aster-image-test-{}-{nonce}", std::process::id()));
    let (a, first) = reserve(&dir, time).unwrap();
    let (b, second) = reserve(&dir, time).unwrap();
    drop((first, second));
    assert_ne!(a, b);
    assert_eq!(a.file_name().unwrap(), "aster-paste-123000000000.png");
    assert!(!expired("aster-paste-123.png", time, time + Duration::from_secs(86400)));
    assert!(expired("aster-paste-123.png", time, time + Duration::from_secs(86401)));
    assert!(!expired("other.png", time, time + Duration::from_secs(86401)));
    fs::remove_file(a).unwrap();
    fs::remove_file(b).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn image_backlog_does_not_delay_text_or_grow_without_limit() {
    let (release, gate) = crossbeam_channel::bounded(1);
    let (worker, _shutdown) = Worker::start(move || gate.recv().unwrap()).unwrap();
    let (done, first) = crossbeam_channel::bounded(1);
    worker.submit(Ok(ClipboardData::Png(Vec::new())), move |result| done.send(result.is_err()).unwrap());
    assert!(first.try_recv().is_err());
    let (done, responses) = crossbeam_channel::unbounded();
    let text = done.clone();
    worker.submit(Ok(ClipboardData::Text("next".into())), move |result| {
        text.send(matches!(result, Ok(Content::Text(value, _)) if value == "next")).unwrap();
    });
    worker.submit(Ok(ClipboardData::Dib(Vec::new())), move |result| {
        done.send(matches!(result, Err(error) if error.kind() == io::ErrorKind::ResourceBusy)).unwrap();
    });
    assert!(responses.try_recv().unwrap());
    assert!(responses.try_recv().unwrap());
    release.send(()).unwrap();
    assert!(first.recv_timeout(Duration::from_secs(5)).unwrap());
}

#[test]
fn paste_results_keep_target_order() {
    use aster_core::app::{App, Effect};
    use aster_gfx::text::Gfx;
    use crate::handler::Font;
    let open = || {
        let local = aster_core::profile::Profile::new("local:a", "A", "shell", &[]);
        let mut app = App::new(Default::default(), vec![local], true, None, std::sync::Arc::new(|| {}));
        app.set_viewport(1000, 700, 1.0);
        app.open_default_tab();
        app.frame(&mut Gfx::new(Font, 1024), false);
        app.take_effects();
        app
    };
    let writes = |app: &mut App| app.take_effects().into_iter().filter_map(|e| {
        if let Effect::Write { bytes, .. } = e { Some(bytes) } else { None }
    }).flatten().collect::<Vec<_>>();
    let mut app = open();
    let mut other = open();
    let a = app.bind_paste(None).unwrap();
    let b = app.bind_paste(None).unwrap();
    let c = other.bind_paste(None).unwrap();
    let mut first = Order::default();
    let mut second = Order::default();
    assert!(first.begin(app.image_paste_target().unwrap(), a));
    assert!(first.begin(app.image_paste_target().unwrap(), b));
    assert!(second.begin(other.image_paste_target().unwrap(), c));
    first.complete(b, reserve_text("next".into(), &Default::default()), |t, r| deliver(&mut app, t, r));
    second.complete(c, reserve_text("other".into(), &Default::default()), |t, r| deliver(&mut other, t, r));
    assert_eq!(writes(&mut other), b"other");
    assert!(writes(&mut app).is_empty());
    first.complete(a, Ok(Content::Image(Prepared::new("image.png".into(), crossbeam_channel::unbounded().0))), |t, r| deliver(&mut app, t, r));
    let bytes = String::from_utf8(writes(&mut app)).unwrap();
    assert!(bytes.contains("image.png") && bytes.ends_with("next"), "{bytes}");
}

#[test]
fn failed_cancelled_and_full_pastes_release_their_slots() {
    let mut queue = Order::default();
    let mut delivered = Vec::new();
    for i in 0..MAX_PENDING { assert!(queue.begin((1, 2), PasteTarget::Bound(i as u64))); }
    assert!(!queue.begin((1, 2), PasteTarget::Bound(50)));
    queue.complete(PasteTarget::Bound(1), reserve_text("next".into(), &Default::default()), |_, _| panic!());
    assert!(queue.bytes > 0);
    queue.complete(PasteTarget::Bound(0), Err(io::ErrorKind::TimedOut.into()), |_, r| delivered.push(r.is_ok()));
    assert_eq!(delivered, [false, true]);
    assert_eq!(queue.bytes, 0);
    assert!(queue.begin((1, 3), PasteTarget::Bound(99)));
    queue.complete(PasteTarget::Bound(2), reserve_text("stale".into(), &Default::default()), |_, _| panic!());
    queue.complete(PasteTarget::Bound(99), reserve_text("current".into(), &Default::default()), |_, r| delivered.push(r.is_ok()));
    assert_eq!(delivered, [false, true, true]);
    assert!(queue.pending.is_empty());
}

#[test]
fn discarded_image_reply_removes_only_unclaimed_png() {
    let root = crate::test_dir::TestDir::new("discarded");
    let dir = root.join("paste");
    let (a, first) = reserve(&dir, SystemTime::now()).unwrap();
    let (b, second) = reserve(&dir, SystemTime::now()).unwrap();
    drop((first, second));
    let mut order = Order::default();
    let t = PasteTarget::Bound(2);
    order.begin((1, 1), PasteTarget::Bound(1));
    order.begin((1, 1), t);
    let (cleanup, discarded) = crossbeam_channel::unbounded();
    let claimed = Prepared::new(b.clone(), cleanup.clone()).claim();
    assert_eq!(claimed, b);
    order.complete(t, Ok(Content::Image(Prepared::new(a.clone(), cleanup))), |_, _| panic!());
    order.begin((2, 1), PasteTarget::Bound(3));
    work(crossbeam_channel::unbounded().1, discarded, &Default::default());
    assert!(!a.exists());
    assert!(b.exists());
    fs::remove_file(b).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn clipboard_results_stalled_ui() {
    let (worker, _shutdown) = Worker::start(|| {}).unwrap();
    let (tx, rx) = crossbeam_channel::unbounded();
    let bytes = 16 << 20;
    for _ in 0..32 {
        let reply = tx.clone();
        let mut text = String::with_capacity(bytes);
        text.push('x');
        worker.clone().submit(Ok(ClipboardData::Text(text)), move |result| reply.send(result).unwrap());
    }
    let pending = rx.try_iter().collect::<Vec<_>>();
    let retained = pending.iter().map(size).sum::<usize>() * std::mem::size_of::<u8>();
    let accepted = pending.iter().filter(|result| result.is_ok()).count();
    eprintln!("clipboard_pending={} accepted={accepted} retained_bytes={retained}", pending.len());
    assert_eq!(pending.len(), 32);
    assert_eq!(retained, MAX_PENDING_TEXT);
    assert_eq!(accepted, 4);
    assert!(pending[4..].iter().all(|result| matches!(result, Err(e) if e.kind() == io::ErrorKind::ResourceBusy)));
    drop(pending);
    worker.submit(Ok(ClipboardData::Text(String::with_capacity(bytes))), move |result| tx.send(result).unwrap());
    assert!(rx.try_recv().unwrap().is_ok());
}

#[test]
fn platform_credit_follows_reply_until_discard() {
    let (worker, _shutdown) = Worker::start(|| {}).unwrap();
    let used = Arc::new(AtomicUsize::new(0));
    let credit = Credit::reserve(&used, 32, 32).unwrap();
    let (send, receive) = crossbeam_channel::bounded(1);
    worker.submit(Ok(ClipboardData::ReservedText(String::with_capacity(32), credit)), move |reply| send.send(reply).unwrap());
    assert_eq!(worker.text_bytes.load(std::sync::atomic::Ordering::Relaxed), 0);
    assert_eq!(used.load(std::sync::atomic::Ordering::Relaxed), 32);
    drop(receive.recv().unwrap());
    assert_eq!(used.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn shutdown_drains_discarded_images_before_exit() {
    let dir = crate::test_dir::TestDir::new("closing-images");
    let (a, first) = reserve(&dir.join("paste"), SystemTime::now()).unwrap();
    let (b, second) = reserve(&dir.join("paste"), SystemTime::now()).unwrap();
    drop((first, second));
    let (release, gate) = crossbeam_channel::bounded(1);
    let (worker, shutdown) = Worker::start(move || gate.recv().unwrap()).unwrap();
    let (enter, started) = crossbeam_channel::bounded(1);
    let (resume, next) = crossbeam_channel::bounded(1);
    worker.submit(Ok(ClipboardData::Png(Vec::new())), move |_| {
        enter.send(()).unwrap();
        next.recv().unwrap();
    });
    release.send(()).unwrap();
    started.recv().unwrap();
    drop(Prepared::new(a.clone(),worker.cleanup.clone()));
    let claimed = Prepared::new(b.clone(),worker.cleanup.clone()).claim();
    let (sent, reply) = crossbeam_channel::bounded(1);
    worker.submit(Ok(ClipboardData::Png(Vec::new())), move |result| sent.send(result.err().unwrap().kind()).unwrap());
    shutdown.close();
    resume.send(()).unwrap();
    shutdown.finish();
    drop(worker);
    assert_eq!(reply.recv().unwrap(),io::ErrorKind::Interrupted);
    assert!(!a.exists());
    assert!(claimed.exists());
}
