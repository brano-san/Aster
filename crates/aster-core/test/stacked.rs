use super::*;

#[test]
fn reveal_focus_visits_a_long_chain_only_once() {
    let mut root = Node::Leaf(1);
    for id in 1..128 { assert!(root.split(id, crate::panes::Side::Right, id + 1)); }
    VISITS.set(0);
    assert!(!root.reveal_stack(128));
    assert_eq!(VISITS.get(), 255);
    assert!(root.toggle_parent_stack(1));
    assert!(!root.reveal_stack(999));
    assert!(root.reveal_stack(128));
    assert!(!root.reveal_stack(128));
}
