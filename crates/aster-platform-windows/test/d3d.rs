use super::*;

fn decoded(bytes: &[u8]) -> Vec<u8> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut pixels).unwrap();
    pixels
}

#[test]
fn png_round_trips_its_rows_and_a_zero_size_window_gives_one_black_pixel() {
    use aster_platform::capture::top_down_bgra;
    let png = top_down_bgra(1, 2, &[3, 2, 1, 0, 6, 5, 4, 255]).unwrap();
    assert_eq!(decoded(&png), [1, 2, 3, 4, 5, 6]);
    for (w, h) in [(0, 0), (0, 5), (5, 0)] {
        assert_eq!(decoded(&top_down_bgra(w, h, &[]).unwrap()), [0, 0, 0]);
    }
    assert!(top_down_bgra(1, 2, &[0; 4]).is_err());
}

#[test]
fn failed_growth_preserves_capacity_and_retries() {
    let (mut capacity, mut storage) = (4, 4);
    assert!(grow(&mut capacity, &mut storage, 7, |_| Err(PlatformError::new(-1, "allocation failed"))).is_err());
    assert_eq!((capacity, storage), (4, 4));
    grow(&mut capacity, &mut storage, 7, Ok).unwrap();
    assert_eq!((capacity, storage), (8, 8));
}

#[test]
fn uploads_require_complete_pixels_inside_the_atlas() {
    let slot = Slot { x: 2, y: 1, w: 2, h: 3 };
    assert!(upload_box(4, slot, 24).is_some());
    assert!(upload_box(4, slot, 23).is_none());
    assert!(upload_box(4, Slot { x: u32::MAX, ..slot }, 24).is_none());
    assert!(upload_box(4, Slot { w: 0, ..slot }, 0).is_none());
}

#[test]
fn failed_resize_keeps_the_old_extent_and_retries() {
    let mut size = (80, 60);
    assert!(resize_to(&mut size, (90, 60), || Err(PlatformError::new(-1, "resize failed"))).is_err());
    assert_eq!(size, (80, 60));
    let mut retried = false;
    resize_to(&mut size, (90, 60), || { retried = true; Ok(()) }).unwrap();
    assert!(retried);
    assert_eq!(size, (90, 60));
}

#[test]
fn capture_ui_publications() {
    use aster_platform::capture::{Capture, Frame};
    let dir = std::env::temp_dir().join(format!("aster-capture-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("shot.png");
    let neighbor = dir.join("shot.tmp");
    std::fs::write(&neighbor, b"keep").unwrap();
    for (width, height) in [(1100, 700), (3840, 2160)] {
        let pixels = vec![0; (width * height * 4) as usize];
        let first = Frame { width, height, pixels };
        let target = path.clone();
        let ui = std::thread::current().id();
        let (published, publication) = std::sync::mpsc::channel();
        let (completed, result) = std::sync::mpsc::channel();
        let capture = Capture::start(Some(first), move |frame| {
            publish_capture(&target, frame).unwrap();
            published.send((std::thread::current().id(), std::fs::metadata(&target).unwrap().len())).unwrap();
            true
        }, move |ok| completed.send(ok).unwrap()).unwrap();
        drop(capture);
        assert!(result.recv().unwrap());
        let bytes = std::fs::metadata(&path).unwrap().len();
        let (thread, written) = publication.recv().unwrap();
        let ui_bytes = if thread == ui { written } else { 0 };
        assert_eq!(written, bytes);
        assert_eq!(ui_bytes, 0);
        eprintln!("capture {width}x{height} ui_png_bytes={ui_bytes} background_png_bytes={bytes} neighbor={}", neighbor.exists());
        assert_eq!(std::fs::read(&neighbor).unwrap(), b"keep");
        assert!(bytes > 0);
        std::fs::remove_file(&path).unwrap();
    }
    let frame = || Frame { width: 1, height: 2, pixels: vec![3, 2, 1, 0, 6, 5, 4, 255] };
    publish_capture(&path, frame()).unwrap();
    assert_eq!(decoded(&std::fs::read(&path).unwrap()), [1, 2, 3, 4, 5, 6]);
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(publish_capture(&path, frame()).is_err());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn tray_last_window_unbinds_frame_resources() {
    let device = D3dRenderer::device(true).unwrap();
    let ctx = &device.gpu.ctx;
    let bound = || unsafe {
        let mut atlases = [None];
        let mut vs = [None];
        let mut ps = [None];
        let mut vertices = None;
        ctx.PSGetShaderResources(0, Some(&mut atlases));
        ctx.VSGetConstantBuffers(0, Some(&mut vs));
        ctx.PSGetConstantBuffers(0, Some(&mut ps));
        ctx.IAGetVertexBuffers(0, 1, Some(&mut vertices), None, None);
        [atlases[0].is_some(), vs[0].is_some(), ps[0].is_some(), vertices.is_some()]
    };
    for (id, edge) in [(1, 4096), (2, 32)] {
        assert_eq!(bound(), [false; 4]);
        crate::window::with_test_window(id, |window| {
            let mut renderer = D3dRenderer::new(&device, window, edge).unwrap();
            let mut frame = DrawList::default();
            frame.rect(aster_gfx::render::Rect::new(0.0, 0.0, 8.0, 8.0), aster_gfx::render::Color::rgb(0x224466));
            assert!(renderer.render(&frame).is_ok());
            assert!(renderer.shown);
            assert_eq!(bound(), [true; 4]);
            drop(renderer);
            assert!(window.sync.waitable.get().is_invalid());
        });
        let slots = bound();
        let retained = usize::from(slots[0]) * (edge as usize).pow(2) * 4 + usize::from(slots[1] || slots[2]) * size_of::<Globals>() + usize::from(slots[3]) * 16384 * size_of::<Instance>();
        eprintln!("frame edge={edge} retained_bytes={retained}");
        assert_eq!(slots, [false; 4]);
        assert_eq!(retained, 0);
    }
}

#[windows::core::implement(windows::Win32::System::Com::IAgileObject)]
struct Released(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl windows::Win32::System::Com::IAgileObject_Impl for Released_Impl {}

impl Drop for Released {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

fn watch_release(set: impl FnOnce(&windows::core::GUID, &windows::core::IUnknown)) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let released = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sentinel: windows::core::IUnknown = Released(released.clone()).into();
    set(&windows::core::GUID::from_u128(0x5e1f_a0b1_4c2d_4e3f_9a8b_7c6d_5e4f_3a2b), &sentinel);
    released
}

#[test]
fn dropping_the_last_renderer_destroys_its_atlas_and_swap_chain() {
    use std::sync::atomic::Ordering;
    let device = D3dRenderer::device(true).unwrap();
    crate::window::with_test_window(3, |window| {
        let mut renderer = D3dRenderer::new(&device, window, 1024).unwrap();
        let mut frame = DrawList::default();
        frame.rect(aster_gfx::render::Rect::new(0.0, 0.0, 8.0, 8.0), aster_gfx::render::Color::rgb(0x224466));
        assert!(renderer.render(&frame).is_ok());
        let atlas = watch_release(|guid, sentinel| unsafe { renderer.atlas.SetPrivateDataInterface(guid, sentinel).unwrap() });
        let swap = watch_release(|guid, sentinel| unsafe { renderer.swap.SetPrivateDataInterface(guid, sentinel).unwrap() });
        drop(renderer);
        assert!(atlas.load(Ordering::SeqCst));
        assert!(swap.load(Ordering::SeqCst));
    });
}

#[test]
fn failed_copy_starts_capture_and_finishes_without_a_frame() {
    let capture = std::sync::OnceLock::new();
    let (done, result) = std::sync::mpsc::channel();
    let error = capture_frame(&capture, || {
        aster_platform::capture::Capture::start(None, |_| panic!(), move |ok| done.send(ok).unwrap()).unwrap()
    }, || Err(PlatformError::new(-1, "copy failed")));
    assert!(error.is_err());
    drop(capture);
    assert!(!result.recv_timeout(std::time::Duration::from_secs(5)).unwrap());
}

#[test]
fn device_instance_reserve_shrinks_after_sixty_small_frames() {
    let (mut capacity, mut storage) = (16_384, 16_384);
    let mut small = 0;
    for n in std::iter::once(70_000).chain(std::iter::repeat_n(100, 60)) {
        resize_instances(&mut capacity, &mut storage, &mut small, n, Ok).unwrap();
    }
    eprintln!("MEASURE device_instance_bytes={}", capacity * size_of::<Instance>());
    assert_eq!((capacity, storage), (16_384, 16_384));
}

#[test]
fn failed_shrink_keeps_the_device_buffer_and_larger_frames_reset_the_counter() {
    let (mut capacity, mut storage, mut small) = (131_072, 1, 59);
    resize_instances(&mut capacity, &mut storage, &mut small, 100, |_| Err(buffer_too_large())).unwrap();
    assert_eq!((capacity, storage, small), (131_072, 1, 0));
    small = 59;
    resize_instances(&mut capacity, &mut storage, &mut small, 70_000, |_| panic!()).unwrap();
    assert_eq!(small, 0);
}

#[test]
fn skipped_frames_release_large_buffer_without_uploading() {
    let mut list = DrawList::default();
    for _ in 0..8192 {
        list.rect(aster_gfx::render::Rect::new(0.0,0.0,1.0,1.0), aster_gfx::render::Color::rgb(7));
    }
    list.terminals.push(0..8192);
    let mut frames = aster_gfx::damage::Frames::default();
    let (mut capacity, mut storage, mut small, mut calls) = (131072,131072,0,0);
    for _ in 0..120 {
        aster_platform::presentation::visit(&mut frames, &list, (40,40), false, |dirty| {
            resize_instances(&mut capacity, &mut storage, &mut small, list.instances.len(), Ok)?;
            calls += usize::from(dirty.is_some());
            Ok::<_,PlatformError>(true)
        }).unwrap();
    }
    eprintln!("MEASURE submissions={calls} buffer={}", capacity * size_of::<Instance>());
    assert_eq!(calls, 1);
    assert_eq!(capacity, 16384);
}

#[test]
fn failed_view_releases_scene_before_retry() {
    let owner = Rc::new(());
    let mut scene = None;
    let mut attempt = |fail| -> Result<(), PlatformError> {
        scene = Some(Scene::new(owner.clone(), |_| {
            if fail { Err(PlatformError::new(-1, "view failed")) } else { Ok(()) }
        })?);
        Ok(())
    };
    assert!(attempt(true).is_err());
    assert_eq!(Rc::strong_count(&owner), 1);
    attempt(false).unwrap();
    assert!(scene.as_ref().unwrap().view.is_some());
    assert_eq!(Rc::strong_count(&owner), 2);
    drop(scene);
    assert_eq!(Rc::strong_count(&owner), 1);
}

#[test]
fn device_keeps_first_render_thread() {
    fn needs_send<T: Send>() {}
    needs_send::<D3dDevice>();
    let device = D3dRenderer::device(true).unwrap();
    device.bind_to_current_thread().unwrap();
    let device = std::thread::spawn(move || {
        assert!(device.bind_to_current_thread().is_err());
        device
    }).join().unwrap();
    device.bind_to_current_thread().unwrap();
}

#[test]
fn frame_upload_rejects_bytes_beyond_buffer_width() {
    let instances = [Instance { kind: 7, ..Default::default() }; 2];
    let bytes = instance_bytes(&instances);
    assert_eq!(bytes.len(), 128);
    assert_eq!(bytes[124..], 7u32.to_ne_bytes());
    let device = D3dRenderer::device(true).unwrap();
    crate::window::with_test_window(1, |window| {
        let renderer = D3dRenderer::new(&device, window, 32).unwrap();
        assert!(renderer.write(&renderer.globals, &bytes[..17]).is_err());
        renderer.write(&renderer.globals, &bytes[..16]).unwrap();
    });
}

#[test]
fn snapshot_peak_bytes() {
    let pixels = vec![0x80; 3840 * 2160 * 4];
    let mut encoded = Vec::new();
    let (counts, peak) = crate::measured_allocations(|| {
        encoded = aster_platform::capture::bottom_up_rgba(3840, 2160, &pixels);
    });
    eprintln!("capture peak={peak} output={} allocations={counts:?}", encoded.len());
    assert!(!encoded.is_empty());
    assert!(peak < encoded.len() + 1024 * 1024);
}
