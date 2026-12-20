use crate::keymap::{format_binding, parse_binding, Action, Binding, Keymap};
use std::collections::{BTreeMap, HashMap};

#[derive(Default)]
struct Edit<'a> {
    last_change: usize,
    appended: Vec<(usize, Binding, &'a str)>,
}

struct Owner<'a> {
    action: &'a Action,
    since: usize,
}

pub(crate) fn apply<'a>(hotkeys: &mut crate::mouse_bindings::Hotkeys, mru: bool, rows: impl Iterator<Item = (&'a Action, &'a str)>) {
    let mut rows = rows.filter_map(|(action, text)| Some((action, text, parse_binding(text)?))).peekable();
    if rows.peek().is_none() { return; }
    let map = Keymap::with_mru(hotkeys, mru);
    let mut owners: HashMap<Binding, Owner> = HashMap::new();
    let mut edits: BTreeMap<Action, Edit> = BTreeMap::new();
    for (step, (action, text, keys)) in (1..).zip(rows) {
        let mut since = step;
        if let Some(previous) = owners.get(&keys) {
            if previous.action == action { since = previous.since; }
            else { edits.get_mut(previous.action).unwrap().last_change = step; }
        } else {
            for other in map.actions_for_binding(&keys) {
                if other == action { since = 0; }
                else { edits.entry(other.clone()).or_default().last_change = step; }
            }
        }
        let edit = edits.entry(action.clone()).or_default();
        edit.last_change = step;
        if since == step || format_binding(&keys) != text {
            edit.appended.push((step, keys.clone(), text));
        }
        owners.insert(keys, Owner { action, since });
    }
    for (action, edit) in edits {
        let mut values: Vec<_> = map.bindings_of(&action).filter(|keys| {
            owners.get(*keys).is_none_or(|owner| owner.action == &action && owner.since == 0)
        }).map(format_binding).collect();
        for (step, keys, text) in edit.appended {
            let owner = &owners[&keys];
            if owner.action == &action && owner.since <= step {
                values.push(if edit.last_change == step { text.to_owned() } else { format_binding(&keys) });
            }
        }
        hotkeys.insert(action.id(), values);
    }
}

#[cfg(test)]
#[path = "../test/binding_import.rs"]
mod tests;
