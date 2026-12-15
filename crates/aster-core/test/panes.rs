use super::*;

fn area() -> Rect {
    Rect::new(0.0, 0.0, 201.0, 101.0)
}

#[test]
fn mixed_splits_follow_visual_reading_order() {
    let mut node = Node::Leaf(1);
    node.split(1, Side::Right, 2);
    node.split(1, Side::Bottom, 3);
    node.split(2, Side::Bottom, 4);
    assert_eq!(node.reading_order(area()), [1, 2, 3, 4]);
}

#[test]
fn splitting_places_the_new_pane_on_the_requested_side() {
    let mut n = Node::Leaf(1);
    assert!(n.split(1, Side::Right, 2));
    assert!(n.split(2, Side::Top, 3));
    assert_eq!(n.panes(), [1, 3, 2]);
    let l = n.layout(area(), 1.0);
    let rect = |id| l.panes.iter().find(|(p, _)| *p == id).unwrap().1;
    assert_eq!(rect(1), Rect::new(0.0, 0.0, 100.0, 101.0));
    assert_eq!(rect(3), Rect::new(101.0, 0.0, 100.0, 50.0));
    assert_eq!(rect(2), Rect::new(101.0, 51.0, 100.0, 50.0));
    assert_eq!(l.splitters.len(), 2);
    assert_eq!(l.splitters[1].path, [true]);
}

#[test]
fn removing_a_pane_collapses_its_split() {
    let mut n = Node::Leaf(1);
    n.split(1, Side::Bottom, 2);
    n.split(2, Side::Left, 3);
    assert!(n.remove(3));
    assert_eq!(n, Node::Split { expanded: None, axis: Axis::Vertical, ratio: 0.5, a: Box::new(Node::Leaf(1)), b: Box::new(Node::Leaf(2)) });
    assert!(n.remove(1));
    assert_eq!(n, Node::Leaf(2));
    assert!(!n.remove(2), "the last pane is never removed by the tree");
}

#[test]
fn ratios_change_by_path_and_by_nudging_the_nearest_divider() {
    let mut n = Node::Leaf(1);
    n.split(1, Side::Right, 2);
    n.set_ratio(&[], 0.25);
    assert_eq!(n.layout(area(), 1.0).panes[0].1.w, 50.0);
    assert!(n.nudge(2, Axis::Horizontal, -0.5));
    assert_eq!(n.layout(area(), 1.0).panes[0].1.w, 10.0);
    assert!(!n.nudge(2, Axis::Vertical, 0.1));
    n.set_ratio(&[], 2.0);
    assert!(matches!(n, Node::Split { ratio, .. } if ratio == 0.95));
}

#[test]
fn neighbors_are_found_geometrically() {
    let mut n = Node::Leaf(1);
    n.split(1, Side::Right, 2);
    n.split(2, Side::Bottom, 3);
    let l = n.layout(area(), 1.0);
    assert_eq!(neighbor(&l, 1, Side::Right), Some(2));
    assert_eq!(neighbor(&l, 3, Side::Left), Some(1));
    assert_eq!(neighbor(&l, 3, Side::Top), Some(2));
    assert_eq!(neighbor(&l, 2, Side::Bottom), Some(3));
    assert_eq!(neighbor(&l, 1, Side::Left), None);
}

#[test]
fn moving_panes_collapses_empty_branches_and_swapping_preserves_split_ratios() {
    let mut root = Node::Leaf(1);
    assert!(root.split(1, Side::Right, 2));
    assert!(root.split(2, Side::Bottom, 3));
    root.set_ratio(&[], 0.3);
    root.set_ratio(&[true], 0.6);
    let rect = Rect::new(0.0, 0.0, 750.0, 450.0);
    let before = root.layout(rect, 1.0);
    assert!(root.swap_panes(1, 3));
    let after = root.layout(rect, 1.0);
    assert_eq!(after.panes[0], (3, before.panes[0].1));
    assert_eq!(after.panes[2], (1, before.panes[2].1));
    assert_eq!(before.splitters, after.splitters);
    assert!(root.move_pane(3, 1, Side::Left));
    assert_eq!(root.panes(), [2, 3, 1]);
    assert!(!root.move_pane(3, 99, Side::Right));
    assert!(!root.swap_panes(2, 99));
    let layout = root.layout(rect, 1.0);
    assert_eq!(layout.splitters.len(), 2);
    assert!(layout.panes.iter().all(|(_, pane)| pane.w > 0.0 && pane.h > 0.0 && pane.right() <= rect.right() && pane.bottom() <= rect.bottom()));
}
#[test]
fn two_and_three_member_stacks_have_a_separate_header_for_each_pane() {
    for count in [2, 3] {
        let mut tree = Node::Leaf(1);
        for id in 2..=count { tree.split(id - 1, Side::Right, id); }
        let Node::Split { expanded, .. } = &mut tree else { unreachable!() };
        *expanded = Some(2);
        let layout = tree.layout(area(), 1.0);
        assert_eq!(layout.stack_headers.len(), count as usize);
        assert!(layout.stack_headers.iter().all(|(_, r)| r.h > 0.0 && r.w > 0.0));
        assert!(layout.stack_headers.windows(2).all(|pair| pair[0].1.bottom() <= pair[1].1.y));
    }
}


#[test]
fn stack_header_scales_at_fractional_dpi() {
    let mut tree = Node::Leaf(1);
    tree.split(1, Side::Bottom, 2);
    let Node::Split { expanded, .. } = &mut tree else { unreachable!() };
    *expanded = Some(1);
    for (scale, height) in [(1.0_f32, 26.0), (1.25, 33.0), (1.5, 39.0)] {
        let headers = tree.layout_scaled(area(), scale.round(), scale).stack_headers;
        assert!(headers.iter().all(|(_, r)| r.h == height));
    }
}

#[test]
fn pane_walks_visit_in_tree_order_and_stop_at_the_first_hit() {
    let mut node = Node::Leaf(1);
    node.split(1, Side::Right, 2);
    node.split(2, Side::Bottom, 3);
    let mut seen = Vec::new();
    assert_eq!(node.find_pane(&mut |id| { seen.push(id); (id == 2).then_some(id * 10) }), Some(20));
    assert_eq!(seen, [1, 2]);
    assert!(node.any_pane(|id| id == 3));
    assert!(!node.any_pane(|id| id == 4));
}

#[test]
fn equalizing_uses_leaf_counts_across_axes_and_preserves_order() {
    let mut node = Node::Leaf(1);
    node.split(1, Side::Right, 2);
    node.split(2, Side::Bottom, 3);
    node.set_ratio(&[], 0.9);
    node.set_ratio(&[true], 0.1);
    assert_eq!(node.equalize(), 3);
    let panes = node.layout(Rect::new(0.0, 0.0, 300.0, 200.0), 0.0).panes;
    assert_eq!(panes[0], (1, Rect::new(0.0, 0.0, 100.0, 200.0)));
    assert_eq!(panes[1], (2, Rect::new(100.0, 0.0, 200.0, 100.0)));
    assert_eq!(panes[2], (3, Rect::new(100.0, 100.0, 200.0, 100.0)));
    let previous = node.clone();
    node.equalize();
    assert_eq!(node, previous);
}

#[test]
fn layout_reuses_paths_and_clears_stale_stack_and_split_geometry() {
    let mut node = Node::Leaf(1);
    node.split(1, Side::Right, 2);
    node.split(2, Side::Top, 3);
    let mut layout = node.layout(area(), 1.0);
    let storage = (layout.panes.as_ptr(), layout.splitters.as_ptr(), layout.splitters[1].path.as_ptr());
    let larger = Rect::new(4.0, 5.0, 345.0, 601.0);
    node.layout_into(larger, 3.0, 1.5, &mut layout);
    assert_eq!(storage, (layout.panes.as_ptr(), layout.splitters.as_ptr(), layout.splitters[1].path.as_ptr()));
    assert_eq!(layout, node.layout_scaled(larger, 3.0, 1.5));
    if let Node::Split { a, b, expanded, .. } = &mut node {
        std::mem::swap(a, b);
        *expanded = Some(2);
    }
    node.layout_into(area(), 1.0, 1.0, &mut layout);
    assert_eq!(layout, node.layout(area(), 1.0));
    assert!(layout.splitters.is_empty());
    assert_eq!(layout.headers, [3, 1]);
    Node::Leaf(2).layout_into(area(), 1.0, 1.0, &mut layout);
    assert_eq!(layout, Node::Leaf(2).layout(area(), 1.0));
}
