#![cfg(target_os = "linux")]

use aster_core::app::App;
use aster_core::config::Config;
use aster_core::profile::Profile;
use aster_gfx::text::{Gfx, TextBackend};
use aster_platform_linux::{GlDevice, GlRenderer, LinuxText};
use aster_vt::fixture::{Chunking, Fixture};
use std::sync::Arc;

#[path = "../../aster-platform/test/prerequisite.rs"]
mod prerequisite;

fn headless() -> Option<GlDevice> {
    prerequisite::prerequisite(GlDevice::headless().ok(), "an EGL device")
}

fn render(app: &mut App, gfx: &mut Gfx<LinuxText>, renderer: &mut GlRenderer) -> Vec<u8> {
    app.woken();
    app.frame(gfx, false);
    for (slot, offset) in &gfx.uploads.rects {
        let len = (slot.w * slot.h * 4) as usize;
        renderer.upload(*slot, &gfx.uploads.data[*offset..*offset + len]);
    }
    gfx.uploads.clear();
    renderer.render(&gfx.dl).expect("render");
    renderer.read_pixels()
}

#[test]
fn a_frame_with_text_colors_and_box_lines_renders_offscreen() {
    let Some(device) = headless() else { return };
    let (w, h) = (900, 420);
    let mut renderer = GlRenderer::offscreen(&device, (w, h), 2048).expect("offscreen renderer");
    let mut gfx = Gfx::new(LinuxText::new(), 2048);
    let mut app = App::new(Config::default(), vec![Profile::new("local:sh", "sh", "/bin/sh", &[])], true, None, Arc::new(|| {}));
    app.set_viewport(w, h, 1.0);
    app.open_default_tab();
    app.frame(&mut gfx, false);
    let terminal = app.focused_terminal().expect("terminal");
    terminal.lock().feed("\x1b]0;aster linux\x07$ ls --color\r\n\x1b[1;34mdir\x1b[0m  \x1b[32mscript.sh\x1b[0m  \x1b[3mitalic\x1b[0m  \x1b[4munderline\x1b[0m  \x1b[4:3mcurl\x1b[0m\r\n┌──┬──┐ ╭──╮ █▓▒░ \u{E0B0}\r\n│ab│cd│ ╰──╯ Привет 日本\r\n└──┴──┘\r\n$ ".as_bytes());
    let pixels = render(&mut app, &mut gfx, &mut renderer);
    assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[0] != pixels[0] || p[1] != pixels[1]), "the frame is not blank");
    if let Some(path) = std::env::var_os("ASTER_RENDER_PNG") {
        std::fs::write(path, aster_platform::capture::bottom_up_rgba(w, h, &pixels)).unwrap();
    }
}

#[test]
fn replay_fixture_renders_the_same_pixels_across_read_boundaries() {
    let Some(device) = headless() else { return };
    let (w, h) = (480, 260);
    let mut renderer = GlRenderer::offscreen(&device, (w, h), 2048).expect("offscreen renderer");
    let mut gfx = Gfx::new(LinuxText::new(), 2048);
    let mut app = App::new(Config::default(), vec![Profile::new("local:sh", "sh", "/bin/sh", &[])], true, None, Arc::new(|| {}));
    let (wake, ready) = std::sync::mpsc::channel();
    gfx.text.set_font_waker(Arc::new(move || { let _ = wake.send(()); }));
    app.set_system_animations(false);
    app.set_viewport(w, h, 1.0);
    app.open_default_tab();
    let terminal = app.focused_terminal().expect("terminal");
    let mut settled = |app: &mut App, gfx: &mut Gfx<LinuxText>| loop {
        let frame = render(app, gfx, &mut renderer);
        if gfx.text.fonts_ready() { break frame; }
        ready.recv_timeout(std::time::Duration::from_secs(30)).expect("font readiness");
    };
    let blank = settled(&mut app, &mut gfx);
    let fixture = Fixture::from_json(include_bytes!("../../aster-vt/test/fixtures/reflow.json")).unwrap();
    let mut expected = None;
    for chunking in Chunking::ALL {
        *terminal.lock() = fixture.verify_and_replay(chunking).unwrap();
        let pixels = settled(&mut app, &mut gfx);
        if let Some(expected) = &expected {
            assert!(pixels == *expected, "frame pixels differ for {chunking:?}");
        } else {
            assert!(pixels != blank, "fixture output must draw visible text");
            expected = Some(pixels);
        }
    }
}

#[test]
fn two_targets_share_a_device_on_the_render_thread() {
    let Some(device) = headless() else { return };
    let first = GlRenderer::offscreen(&device, (8, 8), 32).unwrap();
    let second = GlRenderer::offscreen(&device, (16, 8), 32).unwrap();
    drop(device);
    assert_eq!(second.read_pixels().len(), 16 * 8 * 4);
    drop(second);
    assert_eq!(first.read_pixels().len(), 8 * 8 * 4);
}

#[test]
fn invalid_texture_sizes_keep_the_previous_target_usable() {
    let Some(device) = headless() else { return };
    assert!(GlRenderer::offscreen(&device, (u32::MAX, 1), 32).is_err());
    assert!(GlRenderer::offscreen(&device, (8, 8), u32::MAX).is_err());
    let mut renderer = GlRenderer::offscreen(&device, (8, 8), 32).unwrap();
    renderer.resize(u32::MAX, 1);
    assert_eq!(renderer.read_pixels().len(), 8 * 8 * 4);
    renderer.resize(0, 0);
    assert_eq!(renderer.read_pixels().len(), 4);
}
