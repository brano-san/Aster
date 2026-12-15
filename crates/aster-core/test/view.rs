use super::*;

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
