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
