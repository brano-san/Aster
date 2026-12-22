use super::NodeState;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;

const DIRECT_DEPTH: usize = 64;
const MAX_DEPTH: usize = 256;
const MAX_NODES: usize = 32767;
const INVALID: &str = "invalid session pane tree";

#[derive(Serialize, Deserialize)]
struct Split {
    vertical: bool,
    ratio: f32,
    expanded: Option<usize>,
}

#[derive(Serialize)]
struct Projection {
    #[serde(flatten)]
    root: NodeState,
    splits_v1: Vec<Option<Split>>,
}

fn balanced(nodes: &[&NodeState]) -> NodeState {
    if nodes.len() == 1 { return nodes[0].clone(); }
    let middle = nodes.len() / 2;
    NodeState::Split {
        vertical: true, ratio: middle as f32 / nodes.len() as f32, expanded: None,
        a: Box::new(balanced(&nodes[..middle])), b: Box::new(balanced(&nodes[middle..])),
    }
}

pub(super) fn serialize<S: Serializer>(root: &NodeState, serializer: S) -> Result<S::Ok, S::Error> {
    let mut pending = vec![(root, 0)];
    let mut nodes = 0;
    let (mut deep, mut exact) = (false, true);
    while let Some((node, depth)) = pending.pop() {
        nodes += 1;
        if nodes > MAX_NODES { return Err(serde::ser::Error::custom(INVALID)); }
        deep |= depth > DIRECT_DEPTH;
        exact &= depth <= MAX_DEPTH;
        if let NodeState::Split { a, b, .. } = node {
            pending.push((a, depth + 1));
            pending.push((b, depth + 1));
        }
    }
    if !deep { return root.serialize(serializer); }
    let mut pending = vec![root];
    let mut leaves = Vec::new();
    let mut splits_v1 = Vec::with_capacity(nodes);
    while let Some(node) = pending.pop() {
        if let NodeState::Split { a, b, vertical, ratio, expanded } = node {
            splits_v1.push(Some(Split { vertical: *vertical, ratio: *ratio, expanded: *expanded }));
            pending.push(b);
            pending.push(a);
        } else {
            leaves.push(node);
            splits_v1.push(None);
        }
    }
    if !exact { return balanced(&leaves).serialize(serializer); }
    Projection { root: balanced(&leaves), splits_v1 }.serialize(serializer)
}

#[derive(Deserialize)]
struct Header<'a> {
    kind: String,
    vertical: Option<bool>,
    ratio: Option<f32>,
    expanded: Option<usize>,
    #[serde(borrow)]
    a: Option<&'a RawValue>,
    #[serde(borrow)]
    b: Option<&'a RawValue>,
    splits_v1: Option<Vec<Option<Split>>>,
}

fn rebuild(order: Vec<Option<Split>>, mut leaves: Vec<NodeState>) -> Option<NodeState> {
    let mut stack = Vec::new();
    for split in order.into_iter().rev() {
        if let Some(Split { vertical, ratio, expanded }) = split {
            let (a, left): (NodeState, usize) = stack.pop()?;
            let (b, right) = stack.pop()?;
            let depth = left.max(right) + 1;
            if depth > MAX_DEPTH { return None; }
            stack.push((NodeState::Split { vertical, ratio, expanded, a: Box::new(a), b: Box::new(b) }, depth));
        } else {
            stack.push((leaves.pop()?, 0));
        }
    }
    if !leaves.is_empty() || stack.len() != 1 { return None; }
    Some(stack.pop()?.0)
}

fn decode(root: &RawValue) -> Option<NodeState> {
    let mut pending = vec![(root, 0)];
    let mut leaves = Vec::new();
    let mut order = Vec::new();
    let mut exact = None;
    while let Some((node, depth)) = pending.pop() {
        if depth > MAX_DEPTH || order.len() == MAX_NODES { return None; }
        let header: Header<'_> = serde_json::from_str(node.get()).ok()?;
        if let Some(splits) = header.splits_v1 {
            if depth != 0 || splits.len() > MAX_NODES { return None; }
            exact = Some(splits);
        }
        if header.kind == "split" {
            order.push(Some(Split { vertical: header.vertical?, ratio: header.ratio?, expanded: header.expanded }));
            pending.push((header.b?, depth + 1));
            pending.push((header.a?, depth + 1));
        } else {
            leaves.push(serde_json::from_str(node.get()).ok()?);
            order.push(None);
        }
    }
    if exact.as_ref().is_some_and(|splits| splits.len() != order.len()) { return None; }
    rebuild(exact.unwrap_or(order), leaves)
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<NodeState, D::Error> {
    let raw = Box::<RawValue>::deserialize(deserializer)?;
    decode(&raw).ok_or_else(|| serde::de::Error::custom(INVALID))
}

#[cfg(test)]
#[path = "../test/session_tree.rs"]
mod tests;
