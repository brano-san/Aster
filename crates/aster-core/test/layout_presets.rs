use super::*;
use crate::config::Config;
use crate::keymap::Action;
use crate::profile::Profile;
use aster_gfx::render::Rect;
use std::sync::Arc;

fn rects(node: &Node) -> Vec<(PaneId, Rect)> {
    node.layout(Rect::new(0.0, 0.0, 1200.0, 800.0), 0.0).panes
}

#[test]
fn columns_and_rows_give_every_pane_an_equal_share() {
    let columns = rects(&arrange(&[1, 2, 3], Preset::Columns).unwrap());
    assert_eq!(columns.iter().map(|(id, r)| (*id, r.w.round())).collect::<Vec<_>>(), [(1, 400.0), (2, 400.0), (3, 400.0)]);
    let rows = rects(&arrange(&[1, 2, 3, 4], Preset::Rows).unwrap());
    assert!(rows.iter().all(|(_, r)| r.h.round() == 200.0 && r.w == 1200.0));
}

#[test]
fn the_main_layout_keeps_the_first_pane_large() {
    let main = rects(&arrange(&[7, 8, 9], Preset::Main).unwrap());
    assert_eq!(main[0], (7, Rect::new(0.0, 0.0, 720.0, 800.0)));
    assert_eq!(main[1], (8, Rect::new(720.0, 0.0, 480.0, 774.0)));
    assert_eq!(main[2], (9, Rect::new(720.0, 774.0, 480.0, 26.0)));
    assert_eq!(arrange(&[7], Preset::Main), Some(Node::Leaf(7)));
}

#[test]
fn the_grid_fills_rows_of_square_root_width() {
    let grid = rects(&arrange(&[1, 2, 3, 4, 5], Preset::Grid).unwrap());
    let widths: Vec<_> = grid.iter().map(|(_, r)| r.w.round()).collect();
    assert_eq!(widths, [400.0, 400.0, 400.0, 600.0, 600.0]);
    assert_eq!(grid.iter().filter(|(_, r)| r.y == 0.0).count(), 3);
    assert_eq!(arrange(&[], Preset::Grid), None);
}

#[test]
fn cycling_rearranges_live_panes_without_new_ones() {
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    a.run(Action::SplitRight);
    a.run(Action::SplitBottom);
    let before: std::collections::BTreeSet<_> = a.tabs[a.active].root.panes().into_iter().collect();
    let first = a.tabs[a.active].root.clone();
    a.run(Action::CycleLayout);
    let after = a.tabs[a.active].root.clone();
    assert_ne!(after, first);
    assert_eq!(after.panes().into_iter().collect::<std::collections::BTreeSet<_>>(), before);
    let mut seen = vec![after];
    for _ in 0..3 {
        a.run(Action::CycleLayout);
        seen.push(a.tabs[a.active].root.clone());
    }
    assert!(seen.windows(2).all(|pair| pair[0] != pair[1]));
}
