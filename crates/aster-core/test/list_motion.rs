use super::*;

#[test]
fn wheel_targets_accumulate_and_retarget_from_the_visible_offset() {
    let mut scroll = Scroll::default();
    let now = Instant::now();
    scroll.retarget(0.0, 80.0, true, now);
    scroll.retarget(80.0, 160.0, true, now);
    let mid = now + SLIDE / 2;
    let mut motion = false;
    assert_eq!(scroll.sample(160.0, 500.0, true, mid, &mut motion), 140.0);
    assert!(motion);
    scroll.retarget(160.0, 240.0, true, mid);
    assert_eq!(scroll.visible(240.0, mid), 140.0);
    motion = false;
    assert_eq!(scroll.sample(240.0, 500.0, true, mid + SLIDE, &mut motion), 240.0);
    assert!(!motion);
}

#[test]
fn precise_scroll_and_disabled_animations_apply_immediately() {
    let mut scroll = Scroll::default();
    let now = Instant::now();
    scroll.retarget(0.0, 80.0, true, now);
    let mid = now + SLIDE / 2;
    let target = scroll.visible(80.0, mid) + 7.0;
    scroll.retarget(80.0, target, false, mid);
    let mut motion = false;
    assert_eq!(scroll.sample(target, 500.0, true, mid, &mut motion), 77.0);
    assert!(!motion);
    scroll.retarget(target, 200.0, true, mid);
    assert_eq!(scroll.sample(200.0, 500.0, false, mid, &mut motion), 200.0);
    assert!(!motion);
}

#[test]
fn side_lists_accumulate_precise_wheel() {
    use crate::{app::App, keymap::Action, profile::Profile};
    let mut a = App::new(Default::default(), vec![Profile::new("one", "Shell", "shell", &[])], true, None, std::sync::Arc::new(|| {}));
    a.set_viewport(1200, 300, 1.0);
    for _ in 0..24 { a.open_default_tab(); }
    a.run(Action::ToggleWorkspacesPanel);
    a.run(Action::ToggleSnippetsPanel);
    a.snippet_panel.as_mut().unwrap().names = (0..40).map(|i| i.to_string()).collect();
    a.chrome = a.tab_chrome();
    let w = a.sidebar_geometry_at(a.chrome.workspaces);
    let s = a.snippet_geometry().unwrap();
    let scroll = |a: &mut App, geo: &crate::profile_sidebar::Geometry, step: f32| {
        assert!(a.sidebar_wheel(geo.rect.x + 1.0, geo.rect.y + 1.0, step, Some(geo.row_height * step)));
    };
    for _ in 0..8 { scroll(&mut a, &w, -0.25); }
    assert_eq!(a.workspace_panel, Some(2));
    for _ in 0..3 { scroll(&mut a, &s, -0.25); }
    for _ in 0..4 { scroll(&mut a, &w, 0.25); }
    assert_eq!(a.workspace_panel, Some(1));
    assert_eq!(a.snippet_panel.as_ref().unwrap().scroll, 0);
    scroll(&mut a, &s, -0.25);
    assert_eq!(a.snippet_panel.as_ref().unwrap().scroll, 1);
    for _ in 0..9 { scroll(&mut a, &s, 0.25); }
    assert_eq!(a.snippet_panel.as_ref().unwrap().scroll, 0);
    assert!(a.sidebar_wheel(s.rect.x + 1.0, s.rect.y + 1.0, -1.0, None));
    assert_eq!(a.snippet_panel.as_ref().unwrap().scroll, 3);
}

#[test]
fn presented_scroll_expires_after_resize_or_model_change() {
    let now = Instant::now();
    let mut scroll = Scroll::default();
    scroll.sample(0.0, 100.0, true, now, &mut false);
    scroll.retarget(0.0, 75.0, true, now);
    assert_eq!(scroll.presented(75.0, 100.0), 0.0);
    assert_eq!(scroll.presented(75.0, 90.0), 75.0);
    assert_eq!(scroll.presented(50.0, 100.0), 50.0);
    scroll.retarget(75.0, 80.0, false, now);
    assert_eq!(scroll.presented(80.0, 100.0), 80.0);
}

#[test]
fn precise_wheel_keeps_presented_scroll_until_sample() {
    let now = Instant::now();
    let mut scroll = Scroll::default();
    scroll.sample(0.0, 100.0, true, now, &mut false);
    let next = scroll.wheel(0.0, 100.0, 0.0, Some(-30.0), true, now);
    assert_eq!(scroll.presented(next, 100.0), 0.0);
    scroll.sample(next, 100.0, true, now, &mut false);
    assert_eq!(scroll.presented(next, 100.0), 30.0);
}
