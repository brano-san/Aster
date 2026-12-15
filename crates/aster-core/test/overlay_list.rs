use super::*;
use crate::overlay::{OverlayKind, Pick};

#[test]
fn grouped_picker_keeps_a_fixed_viewport_and_hits_at_the_target() {
    let picks = (0..30).map(|i| Pick {
        label: i.to_string(),
        group: (i / 10).to_string(),
        ..Pick::default()
    }).collect();
    let overlay = Overlay::new(OverlayKind::Profiles, picks);
    let layout = OverlayList::new(Rect::new(0.0, 20.0, 800.0, 600.0), 1.0, &overlay, None);
    let start = layout.target(&overlay);
    let end = layout.reveal(29, start);
    assert_eq!(start, 0.0);
    assert_eq!(end, layout.max);
    let first = layout.geometry(start);
    let last = layout.geometry(end);
    assert_eq!(first.frame, last.frame);
    assert_eq!(last.items.last().unwrap().0, 29);
    let (_, row) = last.items.last().unwrap();
    let mouse = (row.x + 1.0, row.y + 1.0);
    assert_eq!(layout.hit_row(end, mouse), Some(29));
    assert_ne!(layout.hit_row(start, mouse), Some(29));
    assert_eq!(layout.hit_row(end, (row.x, layout.input.y)), None);
}

#[test]
fn shrinking_the_picker_keeps_the_keyboard_selection_in_view() {
    let picks = (0..20).map(|i| Pick { label: i.to_string(), ..Pick::default() }).collect();
    let mut overlay = Overlay::new(OverlayKind::Commands, picks);
    overlay.selected = 8;
    let large = OverlayList::new(Rect::new(0.0, 20.0, 800.0, 600.0), 1.0, &overlay, None);
    let position = large.position(0.0);
    overlay.scroll_offset = Some(position);
    let compact = OverlayList::new(Rect::new(0.0, 20.0, 800.0, 210.0), 1.0, &overlay, None);
    let scroll = compact.target(&overlay);
    assert!(scroll > 0.0);
    let visible = compact.geometry(scroll);
    let (_, selected) = visible.items.iter().find(|(i, _)| *i == overlay.selected).unwrap();
    assert!(selected.y >= visible.list.y && selected.bottom() <= visible.list.bottom());
}

#[test]
fn one_wheel_notch_moves_the_profile_picker_by_one_row() {
    use crate::input::Event;
    use crate::picker::ProfileSection;
    use crate::profile::Profile;
    let custom = (0..30).map(|i| Profile { id: format!("test-{i}"), name: format!("Test {i}"), ..Profile::default() }).collect();
    let config = crate::config::Config { profiles: custom, ..crate::config::Config::default() };
    let mut a = App::new(config, Vec::new(), true, None, std::sync::Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.chrome = a.tab_chrome();
    a.run(crate::keymap::Action::SelectProfileSection(ProfileSection::Own));
    for expected in 1..=3 {
        a.on_event(Event::Wheel { dx: 0.0, dy: -1.0 });
        assert_eq!(a.overlay.as_ref().unwrap().selected, expected);
    }
    a.on_event(Event::Wheel { dx: 0.0, dy: 1.0 });
    assert_eq!(a.overlay.as_ref().unwrap().selected, 2);
    a.on_event(Event::PreciseWheel { dx: 0.0, dy: -10.0, pixels_per_notch: 120.0 });
    assert_eq!(a.overlay.as_ref().unwrap().selected, 2);
}

#[test]
fn scrolling_reuses_overlay_geometry_but_filtering_or_resizing_rebuilds_it() {
    let picks = ["first", "second"].map(|label| Pick { label: label.into(), ..Pick::default() });
    let mut overlay = Overlay::new(OverlayKind::Commands, picks.into());
    let rect = Rect::new(0.0, 0.0, 800.0, 600.0);
    let initial = OverlayList::cached(rect, 1.0, &overlay, None);
    overlay.select(1);
    assert!(std::sync::Arc::ptr_eq(&initial, &OverlayList::cached(rect, 1.0, &overlay, None)));
    overlay.set_query("s");
    let filtered = OverlayList::cached(rect, 1.0, &overlay, None);
    assert!(!std::sync::Arc::ptr_eq(&initial, &filtered));
    assert!(!std::sync::Arc::ptr_eq(&filtered, &OverlayList::cached(rect, 1.25, &overlay, None)));
}

#[test]
fn click_uses_presented_row_mid_scroll_overlay() {
    let mut a = crate::app::App::new(Default::default(), vec![], true, None, std::sync::Arc::new(|| {}));
    a.set_viewport(1000, 520, 1.0);
    a.chrome = a.tab_chrome();
    let mut o = Overlay::new(OverlayKind::Commands, (0..80).map(|i| Pick { label: i.to_string(), ..Pick::default() }).collect());
    let layout = OverlayList::cached(a.chrome.content, a.ui(), &o, None);
    let target = layout.item_height * 3.0;
    o.scroll_offset = Some(layout.position(target));
    let now = std::time::Instant::now();
    a.list_motion.overlay.retarget(0.0, target, true, now);
    for elapsed in [std::time::Duration::ZERO, crate::motion::SLIDE / 4, crate::motion::SLIDE] {
        let scroll = a.list_motion.overlay.sample(target, layout.max, true, now + elapsed, &mut false);
        let (index, row) = layout.geometry(scroll).items[2];
        assert_eq!(crate::view::overlay_hit(&a, &o, row.x + 20.0, row.y + row.h / 2.0), Some(Some(index)));
    }
}
