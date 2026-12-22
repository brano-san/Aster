use super::*;
use crate::session::{PaneState, SessionState};

#[test]
fn deep_split_session_round_trips() {
    let pane = NodeState::Pane(Box::new(PaneState {
        profile: crate::profile::Profile::new("local:a", "A", "a", &[]), lookup: None,
        cwd: None, name: None, host_id: Some(5), buffer: vec!["a".into()],
    }));
    let leaf = serde_json::to_string(&pane).unwrap();
    let mut root = leaf.clone();
    for index in 0..150 {
        root = format!(r#"{{"kind":"split","vertical":{},"ratio":0.3,"expanded":1,"a":{leaf},"b":{root}}}"#, index % 2 == 0);
    }
    let old = format!(r#"{{"windows":[{{"tabs":[{{"focus":150,"root":{root}}}]}}]}}"#);
    assert!(serde_json::from_str::<serde_json::Value>(&old).is_err());
    let saved = SessionState::parse(&old).unwrap();
    let compatible = saved.to_text();
    let mut value: serde_json::Value = serde_json::from_str(&compatible).unwrap();
    let root = &mut value["windows"][0]["tabs"][0]["root"];
    let legacy: NodeState = serde_json::from_value(root.clone()).unwrap();
    fn leaves(node: &NodeState) -> usize {
        match node { NodeState::Split { a, b, .. } => leaves(a) + leaves(b), _ => 1 }
    }
    assert_eq!(leaves(&legacy), 151);
    let restored = SessionState::parse(&compatible).unwrap();
    assert_eq!(restored, saved);
    root["splits_v1"][0] = serde_json::Value::Null;
    assert!(SessionState::parse(&value.to_string()).is_none());
}

fn deep(depth: usize) -> SessionState {
    let leaf = |i: usize| NodeState::Pane(Box::new(PaneState {
        profile: crate::profile::Profile::new("local:a", "A", "a", &[]), lookup: None,
        cwd: None, name: Some(i.to_string()), host_id: None, buffer: Vec::new(),
    }));
    let mut root = leaf(depth);
    for i in (0..depth).rev() {
        root = NodeState::Split { vertical: i % 2 == 0, ratio: 0.5, expanded: None, a: Box::new(leaf(i)), b: Box::new(root) };
    }
    let tab = |root| crate::session::TabState { pinned: false, root, focus: 0, title: None, color: None };
    SessionState { windows: vec![crate::session::WindowState { tabs: vec![tab(leaf(0)), tab(root)], ..Default::default() }], ..Default::default() }
}

fn names(node: &NodeState, out: &mut Vec<String>) {
    match node {
        NodeState::Split { a, b, .. } => { names(a, out); names(b, out); }
        NodeState::Pane(pane) => out.push(pane.name.clone().unwrap()),
        NodeState::Viewer { .. } => {}
    }
}

#[test]
fn a_tab_split_beyond_the_depth_limit_keeps_every_pane_and_the_other_tabs() {
    for depth in [256, 257, 400] {
        let state = deep(depth);
        let restored = SessionState::parse(&state.to_text()).unwrap_or_else(|| panic!("depth {depth} cannot be read back"));
        assert_eq!(restored == state, depth == 256);
        assert_eq!(restored.windows[0].tabs[0], state.windows[0].tabs[0]);
        let mut panes = Vec::new();
        names(&restored.windows[0].tabs[1].root, &mut panes);
        assert_eq!(panes, (0..=depth).map(|i| i.to_string()).collect::<Vec<_>>());
    }
}

#[test]
fn saved_split_ratios_out_of_range_are_clamped_and_non_numbers_reject_the_file() {
    let text = deep(1).to_text();
    assert!(text.contains(r#""ratio":0.5"#));
    for ratio in ["1e39", "-1e39", "-3", "7"] {
        let state = SessionState::parse(&text.replace(r#""ratio":0.5"#, &format!(r#""ratio":{ratio}"#))).unwrap();
        let mut a = crate::support::with_tabs(crate::profile::Profile::new("local:a", "A", "a", &[]), 0);
        a.restore(&state.windows[0]);
        let crate::panes::Node::Split { ratio, .. } = a.tabs[1].root else { panic!() };
        assert!((0.05..=0.95).contains(&ratio));
        assert!(SessionState::parse(&SessionState { windows: vec![a.snapshot()], ..Default::default() }.to_text()).is_some());
    }
    for ratio in ["null", "\"wide\"", "NaN"] {
        assert!(SessionState::parse(&text.replace(r#""ratio":0.5"#, &format!(r#""ratio":{ratio}"#))).is_none());
    }
}
