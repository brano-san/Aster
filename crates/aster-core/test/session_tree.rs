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
