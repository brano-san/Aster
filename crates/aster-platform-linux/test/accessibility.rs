use super::text::{range_bounds, string_at, text_slice};
use super::*;
use aster_core::accessibility::TextLine;

#[test]
fn text_offsets_count_unicode_scalars_and_follow_wrapped_lines() {
    let text = Text {
        value: "a界e\u{301}\nnext".into(),
        selection: Some((1, 4)),
        caret: Some(4),
        lines: vec![
            TextLine {
                start: 0,
                end: 5,
                bounds: Rect::new(1., 2., 80., 14.),
                offsets: vec![0., 8., 24., 24., 32., 32.],
            },
            TextLine {
                start: 5,
                end: 9,
                bounds: Rect::new(1., 16., 80., 14.),
                offsets: vec![0., 8., 16., 24., 32.],
            },
        ],
    };
    let text = super::text::Indexed::new(text.into());
    assert_eq!(text_slice(&text, 1, 4), "界e\u{301}");
    assert_eq!(text_slice(&text, 5, -1), "next");
    assert_eq!(text_slice(&text, 15, -1), "");
    assert_eq!(string_at(&text, 3, 0), ("\u{301}".into(), 3, 4));
    assert_eq!(string_at(&text, 4, 3), ("a界e\u{301}\n".into(), 0, 5));
    assert_eq!(string_at(&text, 5, 3), ("next".into(), 5, 9));
    assert_eq!(range_bounds(&text, 1, 2), Some(Rect::new(9., 2., 16., 14.)));
    assert_eq!(range_bounds(&text, 2, 4), Some(Rect::new(25., 2., 8., 14.)));
    assert_eq!(range_bounds(&text, 2, 3), Some(Rect::new(25., 2., 8., 14.)));
    assert_eq!(range_bounds(&text, 3, 7), Some(Rect::new(1., 2., 32., 28.)));
}

#[test]
fn text_differences_keep_wide_characters_and_combining_marks_at_scalar_offsets() {
    assert_eq!(text_changes("a界旧e\u{301}", "a界新しいe\u{301}"), [(2, "旧", "新しい")]);
}

#[test]
fn scrolling_checks_both_ends_in_scalar_positions() {
    for kind in 0..=6 {
        assert_eq!(text::scroll_target(2, 0, 3, kind), None);
    }
    assert_eq!(text::scroll_target(2, 0, 2, 1), Some((1, Some(false))));
    assert_eq!(text::scroll_target(0, 0, 0, 0), Some((0, Some(true))));
}

#[test]
fn child_index_preserves_sibling_order_across_nested_groups() {
    let node = |id, parent| Node {
        id, parent, role: Role::List, name: String::new(), bounds: Rect::new(0., 0., 1., 1.),
        focusable: false, selected: false, invokable: false, control: None, text: None,
    };
    let tree = Tree {
        nodes: vec![node(ROOT, None), node(4, Some(ROOT)), node(3, Some(4)), node(2, Some(ROOT))],
        ..Tree::default()
    };
    assert_eq!(child_index(&tree), HashMap::from([(ROOT, vec![4, 2]), (4, vec![3])]));
}

#[test]
fn cached_text_boundaries_respect_offsets_and_document_identity() {
    let a = super::text::Indexed::new(Text { value: "界 word".into(), ..Text::default() }.into());
    let b = super::text::Indexed::new(Text { value: "abc".into(), ..Text::default() }.into());
    for _ in 0..2 {
        assert_eq!(string_at(&a, 3, 1), ("word".into(), 2, 6));
        assert_eq!(super::text::legacy(&a, 3, 1, 0), ("word".into(), 2, 6));
        assert_eq!(super::text::legacy(&b, 1, 1, 0), ("abc".into(), 0, 3));
    }
}

#[test]
fn repeated_tail_requests_reuse_document_segments() {
    let doc = text::Indexed::new(Text { value: "A. B!\n".repeat(10_000), ..Default::default() }.into());
    for kind in 1..=4 {
        let expected = string_at(&doc, 59_998, kind);
        text::STEPS.set(0);
        for _ in 0..1000 { assert_eq!(string_at(&doc, 59_998, kind), expected); }
        assert_eq!(text::STEPS.get(), 0);
    }
}

#[test]
fn the_tree_is_wanted_only_while_a_reader_is_on_or_the_status_is_unknown() {
    assert!(!demand::wanted(Some(false), Some(false)));
    assert!(demand::wanted(Some(true), Some(false)));
    assert!(demand::wanted(Some(false), Some(true)));
    assert!(demand::wanted(None, None));
}

fn replay(old: &str, new: &str) -> usize {
    let mut text: Vec<char> = old.chars().collect();
    let mut sent = 0;
    for (offset, deleted, inserted) in text_changes(old, new) {
        let removed: String = text.splice(offset..offset + deleted.chars().count(), inserted.chars()).collect();
        assert_eq!(removed, deleted);
        sent += deleted.len() + inserted.len();
    }
    assert_eq!(text.into_iter().collect::<String>(), new);
    sent
}

#[test]
fn text_changes_rebuild_the_new_document_after_scrolling() {
    let lines = |range: std::ops::Range<usize>| range.map(|line| format!("строка {line}")).collect::<Vec<_>>().join("\n");
    assert!(replay(&lines(0..100), &lines(1..101)) < 64);
    assert!(replay(&lines(0..100), &lines(30..130)) < 1200);
    assert!(replay(&format!("{}\n$ make", lines(0..100)), &format!("{}\nready\n$ ", lines(1..100))) < 64);
    replay(&lines(0..10), &lines(50..60));
    replay(&"\n".repeat(50), &format!("a{}", "\n".repeat(50)));
    replay(&"x\n".repeat(50), "x\nx\ny");
    replay("", "a\nb\nc\nd");
    replay("a\nb\nc\nd", "");
}

#[test]
fn a_scrolled_line_sends_only_the_lines_that_changed() {
    let snapshot = |first: usize| {
        let value = (first..first + 10_000).map(|line| format!("output line {line}")).collect::<Vec<_>>().join("\n");
        let node = Node {
            id: ROOT, parent: None, role: Role::Terminal, name: String::new(), bounds: Rect::default(),
            focusable: true, selected: false, invokable: false, control: None, text: Some(Text { value, ..Text::default() }.into()),
        };
        Snapshot { tree: Tree { nodes: vec![node], ..Tree::default() }, origin: None }
    };
    let (old, new) = (snapshot(0), snapshot(1));
    let events = change_events(1, Some(&old), Some(&new), &mut None);
    let sent: usize = events.iter().map(|event| match &event.data { Payload::Text(text) => text.len(), _ => 0 }).sum();
    assert!(sent > 0 && sent < 1024, "{sent}");
}

#[test]
fn controls_report_states_actions_and_changes() {
    use aster_core::accessibility::Control;
    let snapshot = |control: Control| {
        let root = Node {
            id: ROOT, parent: None, role: Role::Window, name: String::new(), bounds: Rect::default(),
            focusable: false, selected: false, invokable: false, control: None, text: None,
        };
        let node = Node { id: 2, parent: Some(ROOT), role: Role::CheckBox, focusable: true, control: Some(Box::new(control)), ..root.clone() };
        Snapshot { tree: Tree { nodes: vec![root, node], ..Tree::default() }, origin: None }
    };
    let old = snapshot(Control { checked: Some(false), ..Control::default() });
    let new = snapshot(Control { checked: Some(true), description: "Details".into(), disabled: true, ..Control::default() });
    let bit = |snapshot: &Snapshot, bit: u32| state_bits(&snapshot.tree.nodes[1], None) >> bit & 1 == 1;
    assert_eq!([4, 8, 24, 41].map(|state| bit(&old, state)), [false, true, true, true]);
    assert_eq!([4, 8, 24, 41].map(|state| bit(&new, state)), [true, false, false, true]);
    assert_eq!(node_action(&old.tree.nodes[1]), Some(("toggle", Action::Toggle(2))));
    assert_eq!(node_action(&new.tree.nodes[1]), None);
    let events = change_events(1, Some(&old), Some(&new), &mut None);
    assert_eq!(events.iter().map(|event| (event.member, event.detail, event.first)).collect::<Vec<_>>(), [
        ("PropertyChange", "accessible-description", 0), ("StateChanged", "enabled", 0), ("StateChanged", "sensitive", 0), ("StateChanged", "checked", 1),
    ]);
}

#[test]
fn a_combo_box_reports_its_list_and_replaces_its_value() {
    use aster_core::accessibility::{Control, Text};
    let node = |expanded, disabled| Node {
        id: 2, parent: Some(ROOT), role: Role::ComboBox, name: "Size".into(), bounds: Rect::default(), focusable: true, selected: false, invokable: false,
        text: Some(Text { value: "1é3".into(), ..Default::default() }.into()),
        control: Some(Box::new(Control { expanded: Some(expanded), settable: true, disabled, ..Default::default() })),
    };
    let bits = |node: &Node| [7, 9, 10].map(|bit| state_bits(node, None) >> bit & 1 == 1);
    assert_eq!(bits(&node(false, false)), [true, true, false]);
    assert_eq!(bits(&node(true, true)), [false, true, true]);
    assert_eq!(node_action(&node(false, false)), Some(("expand", Action::Expand(2, true))));
    assert_eq!(node_action(&node(true, false)), Some(("collapse", Action::Expand(2, false))));
    assert!(Interfaces::for_node(&node(false, false)).editable && !Interfaces::for_node(&node(false, true)).editable);
    assert_eq!(replaced("1é3", 1, 2, "2").as_deref(), Some("123"));
    assert_eq!(replaced("1é3", 3, 3, "4").as_deref(), Some("1é34"));
    assert_eq!(replaced("1é3", 1, -1, "").as_deref(), Some("1"));
    assert_eq!(replaced("1é3", 4, 4, "5"), None);
    assert_eq!(replaced("1é3", -1, 2, ""), None);
}
