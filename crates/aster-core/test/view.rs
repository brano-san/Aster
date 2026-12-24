use super::*;
use super::pane::{display_prefix, BACKGROUND_LAYOUTS};
use aster_vt::Size;
use crate::overlay::{Overlay, OverlayKind};

#[test]
fn full_atlas_schedules_one_retry_and_recovers_after_neighbors_leave() {
    use crate::file_viewer::{Document, Source};
    use std::sync::Arc;
    let mut a = App::new(Default::default(), vec![], true, None, Arc::new(|| {}));
    let mut g = Gfx::new(crate::support::Mono, 64);
    let rect = Rect::new(0.0, 0.0, 640.0, 480.0);
    let bitmap = aster_vt::bitmap::Bitmap { source_size: [64, 64], size: [64, 64], rgba: vec![255; 64 * 64 * 4] };
    a.file_view_loaded(Source::Local("image.png".into()), Ok(Arc::new(Document::Image(bitmap))), None, None);
    let id = a.focused_pane().unwrap();
    let m = a.metrics_for(&mut g);
    for pass in 0..3 {
        g.begin(a.theme.background);
        a.image_deadline = None;
        if pass < 2 {
            for key in 100..200 {
                if !g.has_image(key) { g.add_image(key, 64, 64, vec![0; 64 * 64 * 4]); }
                if !g.image(key, rect) { break; }
            }
        }
        let start = g.dl.instances.len();
        a.draw_file_view(&mut g, id, rect, rect, m);
        assert_eq!(a.image_deadline.is_some(), pass == 0);
        let drawn = &g.dl.instances[start..];
        assert!(drawn.len() > 1);
        assert_eq!(drawn.iter().any(|i| i.kind == aster_gfx::render::kind::IMAGE), pass == 2);
    }
}

#[test]
fn bounded_hover_labels_preserve_utf8_and_short_strings() {
    assert!(matches!(display_prefix("界αβ", 1), std::borrow::Cow::Borrowed(_)));
    assert_eq!(display_prefix(&"界αβ".repeat(20000), 1), "界αβ…");
    assert_eq!(display_prefix("", 0), "");
}

#[test]
fn fence_label_truncation_does_not_change_language() {
    let name = format!("sh{}", "界".repeat(100000));
    assert_eq!(display_prefix(&name, 2), "sh界界界界…");
    assert!(!crate::file_viewer::shell_block(&name));
    assert_eq!(display_prefix("sh", 10), "sh");
}

#[test]
fn background_launches_share_one_layout_and_keep_queue_order() {
    let profile = crate::profile::Profile::new("local:a","A","shell",&[]);
    let mut a = App::new(Default::default(), vec![profile], true, None, std::sync::Arc::new(|| {}));
    a.set_viewport(1100, 700, 1.0);
    a.open_default_tab();
    for _ in 1..8 { a.run(crate::keymap::Action::SplitRight); }
    a.chrome = a.tab_chrome();
    let mut g = Gfx::new(crate::support::Mono, 1024);
    let m = a.metrics_for(&mut g);
    let ids: Vec<_> = a.tabs[0].root.panes().into_iter().rev().collect();
    assert_eq!(ids.len(), 8);
    a.background_launches.clone_from(&ids);
    a.take_effects();
    BACKGROUND_LAYOUTS.set(0);
    a.prepare_background_tabs(m);
    let spawned: Vec<_> = a.take_effects().into_iter().filter_map(|e| match e {
        crate::app::Effect::Spawn { pane, .. } => Some(pane),
        _ => None,
    }).collect();
    assert_eq!(spawned, ids);
    assert_eq!(BACKGROUND_LAYOUTS.get(), 1);
}

#[test]
fn cached_row_retries_after_atlas_pressure() {
    let mut config = crate::config::Config::default();
    config.terminal.ligatures = false;
    config.privacy.mask_secrets = crate::config::MaskSecrets::Off;
    let mut app = crate::support::ready(config);
    let id = app.focused_pane().unwrap();
    let mut gfx = Gfx::new(crate::support::Mono, 32);
    let m = app.metrics_for(&mut gfx);
    let rect = Rect::new(0.0, 0.0, 200.0, 100.0);
    app.panes.get_mut(&id).unwrap().fixed_grid = true;
    let terminal = app.focused_terminal().unwrap();
    terminal.lock().resize(Size::new(10, 2));
    terminal.lock().feed(b"\x1b[?25lAAAAAAAAAA\r\nAAAAAAAAAA");
    gfx.add_image(1, 31, 31, vec![255; 31 * 31 * 4]);
    for pass in 0..5 {
        gfx.begin(app.theme.background);
        if pass < 2 { assert!(gfx.image(1, rect)); }
        app.draw_pane(&mut gfx, id, (rect, rect), true, (m, 0.0, 0.0), (1.0, false));
        let rows = &app.panes[&id].row_cache.rows;
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row.text.len(), if pass < 2 { 0 } else { 10 }, "pass {pass}");
            if pass == 4 { assert!(!row.dirty); }
        }
        assert!(app.image_deadline.is_none());
    }
}

#[test]
fn small_images_defer_after_eviction_and_keep_layer_order() {
    let mut app = crate::support::ready(Default::default());
    let id = app.focused_pane().unwrap();
    let terminal = app.focused_terminal().unwrap();
    let mut gfx = Gfx::new(crate::support::Mono, 64);
    let m = app.metrics_for(&mut gfx);
    let rect = Rect::new(0.0, 0.0, 320.0, 160.0);
    app.prepare_pane(id, Size::new(30, 8), m);
    terminal.lock().feed(b"\x1b[?25lA\x1b[H\x1b_Ga=T,f=24,s=1,v=1,i=1,z=-2,C=1;AQID\x1b\\");
    let key = terminal.lock().visible_images().next().unwrap().key;
    for (pass, expected) in [1, 2, 2, 3, 4].into_iter().enumerate() {
        gfx.begin(app.theme.background);
        if pass == 1 {
            terminal.lock().feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=2,z=-1,C=1;BAUG\x1b\\\x1b_Ga=p,i=1,p=2,z=1,C=1\x1b\\");
        }
        if pass == 3 {
            gfx.streamed_image(99, [63, 63], &vec![255; 63 * 63 * 4], rect, [0.0, 0.0, 1.0, 1.0]);
            assert!(gfx.has_image(key));
            assert!(gfx.resident_slot(key).is_none());
        }
        app.draw_pane(&mut gfx, id, (rect, rect), true, (m, 0.0, 0.0), (1.0, false));
        assert_eq!(app.frame_cells.unlocked_uploads, expected);
        if matches!(pass, 1 | 2 | 4) {
            let range = &gfx.dl.terminals[0];
            let images = gfx.dl.instances.iter().enumerate().filter(|(_, i)| i.kind == aster_gfx::render::kind::IMAGE).collect::<Vec<_>>();
            assert_eq!(images.len(), 3);
            assert!(range.contains(&images[1].0) && images[2].0 >= range.end);
            assert_eq!(images[0].1.uv, images[2].1.uv);
            assert_ne!(images[0].1.uv, images[1].1.uv);
        }
    }
}

#[test]
fn centered_text_wider_than_its_box_starts_inside_the_box() {
    let mut g = Gfx::new(crate::support::Mono, 512);
    let style = FontStyle::new(FontFamily::Ui, 13.0, false);
    let r = Rect::new(100.0, 10.0, 60.0, 20.0);
    centered(&mut g, r, "far wider than sixty", style, Color::rgb(0));
    assert!(!g.dl.instances.is_empty());
    assert!(g.dl.instances.iter().all(|i| i.rect[0] >= r.x && i.rect[0] + i.rect[2] <= r.right()));
    g.dl.instances.clear();
    centered(&mut g, r, "ab", style, Color::rgb(0));
    assert_eq!(g.dl.instances[0].rect[0], 122.0);
}

#[test]
fn right_aligned_details_never_cover_the_label_in_a_narrow_list() {
    let mut a = crate::support::ready(Default::default());
    a.set_viewport(404, 312, 1.0);
    a.chrome = a.tab_chrome();
    a.set_system_animations(false);
    let label = "Default workspace name";
    for (label, hint) in [(label, "Current - Tabs: 1, detached"), ("Short", "A detail far longer than its share")] {
        let pick = crate::overlay::Pick { label: label.into(), hint: hint.into(), value: "x".into(), ..Default::default() };
        a.overlay = Some(Overlay::new(OverlayKind::Sessions, vec![pick]));
        let mut g = Gfx::new(crate::support::Mono, 512);
        a.frame(&mut g, false);
        let row = overlay_geometry(&a, a.overlay.as_ref().unwrap()).items[0].1;
        let mut spans: Vec<[f32; 4]> = g.dl.instances.iter().filter(|i| i.kind == aster_gfx::render::kind::GLYPH && i.rect[2] == 6.0 && i.rect[1] >= row.y && i.rect[1] + i.rect[3] <= row.bottom()).map(|i| i.rect).collect();
        assert!(!spans.is_empty());
        let drawn = spans.len();
        spans.sort_by(|a, b| a[0].total_cmp(&b[0]));
        assert!(spans.windows(2).all(|pair| pair[1][0] >= pair[0][0] + pair[0][2]), "{label}");
        if label == "Short" { assert!(drawn > 5 + (row.w * 0.42 / 8.0) as usize); }
        a.overlay = None;
    }
}
