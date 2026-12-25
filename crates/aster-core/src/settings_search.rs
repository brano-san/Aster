use crate::i18n::t;
use crate::keymap::Action;
use crate::settings::{PROFILES, SETTINGS, SHORTCUTS};

#[cfg(test)]
thread_local! { static PREPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

pub(crate) fn fold_query(raw: &str) -> String {
    #[cfg(test)]
    PREPARED.set(PREPARED.get() + 1);
    folded(raw.trim())
}

fn folded(text: &str) -> String {
    text.chars().map(crate::fuzzy::fold).collect()
}

pub(crate) fn found(hay: &str, query: &str) -> bool {
    let hay = folded(hay);
    query.split_whitespace().all(|word| hay.contains(word))
}

pub(crate) fn match_rank(query: &str, labels: &[&str], hints: &[&str], key: &str) -> u8 {
    let mut rank = 5;
    for label in labels {
        let label = folded(label);
        if label == query { return 0; }
        if label.starts_with(query) { rank = 1; }
        else if rank > 2 && query.split_whitespace().all(|word| label.split(|c: char| !c.is_alphanumeric()).any(|part| part.starts_with(word))) { rank = 2; }
    }
    if rank <= 2 { return rank; }
    if hints.iter().any(|hint| found(hint, query)) { return 3; }
    if found(key, query) { return 4; }
    5
}

pub(crate) fn profile_shortcut(action: &Action) -> bool {
    matches!(action, Action::OpenProfile(_) | Action::OpenProfileGroup(_) | Action::SelectProfileGroup(_) | Action::SelectProfileSection(_))
}

fn key_rank(keys: &[String], query: &str) -> Option<u8> {
    let parts = |text: &str| text.split(['-', '+', ' ']).filter(|part| !part.is_empty()).map(str::to_lowercase).collect::<Vec<_>>();
    let wanted = parts(query);
    keys.iter().map(|key| parts(key)).filter(|key| !wanted.is_empty() && wanted.iter().all(|part| key.contains(part)))
        .map(|key| if key.len() == wanted.len() { 0 } else { 3 }).min()
}

pub(crate) fn shortcut_rank(action: &Action, name: Option<&str>, keys: &[String], query: &str) -> Option<u8> {
    let source = action.source_label_for(name);
    let label = action.label_for(name);
    let id = action.id();
    let hay = if profile_shortcut(action) {
        format!("{SHORTCUTS} {} {PROFILES} {} {source} {label} {id}", t(SHORTCUTS), t(PROFILES))
    } else {
        format!("{SHORTCUTS} {} hotkey {source} {label} {id}", t(SHORTCUTS))
    };
    let by_name = found(&hay, query).then(|| match_rank(query, &[&label, &source], &[], &id));
    by_name.into_iter().chain(key_rank(keys, query)).min()
}

pub(crate) fn item_matches(item: usize, query: &str) -> bool {
    let s = &SETTINGS[item];
    let aliases = if s.key == "picker.quick-connect" {
        let label = "Default quick connection";
        let hint = "Connection type used for addresses without a protocol";
        format!(" {label} {} {hint} {}", t(label), t(hint))
    } else {
        String::new()
    };
    found(&format!("{} {} {} {} {} {} {}{aliases}", s.section, t(s.section), s.label, t(s.label), s.hint, t(s.hint), s.key), query)
}

#[cfg(test)]
#[path = "../test/settings_search.rs"]
mod tests;
