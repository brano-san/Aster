use crate::builtin_sources::BuiltinSource;
use crate::config::Config;
use crate::i18n::t;
use crate::profile::{ProfileDefaults, ProfileGroup};
use crate::settings::ProfileRow;
use crate::settings_search::{fold_query, found};
use std::collections::{BTreeMap, BTreeSet};

mod actions;
mod ssh_actions;
pub(crate) use actions::{profile_creation, profile_icons, profile_templates};
pub(crate) mod editor;
pub(crate) mod layout;

pub(crate) const KINDS: [&str; 4] = ["local", "ssh", "serial", "socket"];

pub(crate) fn kind_label(kind: &str) -> &'static str {
    match kind {
        "ssh" => t("SSH"),
        "serial" => t("Serial"),
        "socket" => t("Network"),
        _ => t("Local"),
    }
}

fn group_key(group: &ProfileGroup) -> &str {
    if group.id.is_empty() { &group.name } else { &group.id }
}

fn resolve(groups: &[ProfileGroup], key: &str) -> Option<usize> {
    if key.is_empty() {
        return None;
    }
    groups.iter().position(|g| g.id == key).or_else(|| groups.iter().position(|g| g.name == key))
}

fn can_parent(groups: &[ProfileGroup], child: Option<usize>, mut parent: usize) -> bool {
    let mut seen = BTreeSet::new();
    loop {
        if Some(parent) == child || !seen.insert(parent) {
            return false;
        }
        match groups[parent].parent.as_deref().and_then(|key| resolve(groups, key)) {
            Some(next) => parent = next,
            None => return true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Header {
    Group(String),
    Ungrouped,
    Source(BuiltinSource),
}

impl Header {
    pub(crate) fn group_index(&self, groups: &[ProfileGroup]) -> Option<usize> {
        if let Self::Group(key) = self { resolve(groups, key) } else { None }
    }

    pub(crate) fn label<'a>(&'a self, groups: &'a [ProfileGroup]) -> &'a str {
        match self {
            Self::Group(key) => self.group_index(groups).map_or(key, |i| &groups[i].name),
            Self::Ungrouped => t("Ungrouped"),
            Self::Source(source) => source.label(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TreeKind {
    Header(Header),
    Profile(usize),
    NewGroup,
    NewProfile,
    DefaultsHeader,
    Defaults(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TreeRow {
    pub kind: TreeKind,
    pub depth: usize,
}

impl TreeRow {
    pub(crate) fn indent(&self, scale: f32) -> f32 {
        16.0 * self.depth as f32 * scale
    }
}

fn profile_header(groups: &[ProfileGroup], index: &crate::group_index::Index<'_>, row: &ProfileRow) -> Header {
    if let Some(source) = row.source { return Header::Source(source); }
    crate::group_index::assigned(row.group.as_deref()).map_or(Header::Ungrouped, |name| {
        Header::Group(index.named(name).map_or(name, |i| group_key(&groups[i])).into())
    })
}

fn shown_groups(groups: &[ProfileGroup], children: &[Vec<usize>], members: &BTreeMap<Header, Vec<usize>>, counts: &BTreeMap<Header, usize>, show_hidden: bool) -> Vec<bool> {
    if show_hidden {
        return vec![true; groups.len()];
    }
    let mut parent = vec![None; groups.len()];
    let mut shown = vec![false; groups.len()];
    let mut pending = Vec::new();
    for (i, group) in groups.iter().enumerate() {
        for &child in &children[i] { parent[child] = Some(i); }
        let header = Header::Group(group_key(group).into());
        let visible = members.get(&header).is_some_and(|profiles| !profiles.is_empty());
        let empty = counts.get(&header).is_none_or(|&count| count == 0) && children[i].is_empty();
        if visible || empty { pending.push(i); }
    }
    while let Some(i) = pending.pop() {
        if !std::mem::replace(&mut shown[i], true) { pending.extend(parent[i]); }
    }
    shown
}

pub(crate) fn tree(groups: &[ProfileGroup], profiles: &[ProfileRow], collapsed: &BTreeSet<Header>, query: &str, show_hidden: bool) -> Vec<TreeRow> {
    filtered_tree(groups, profiles, collapsed, &fold_query(query), show_hidden)
}

pub(crate) fn filtered_tree(groups: &[ProfileGroup], profiles: &[ProfileRow], collapsed: &BTreeSet<Header>, query: &str, show_hidden: bool) -> Vec<TreeRow> {
    let mut rows = Vec::new();
    let index = crate::group_index::Index::new(groups);
    let mut members = BTreeMap::<_, Vec<_>>::new();
    let mut counts = BTreeMap::<_, usize>::new();
    for (i, p) in profiles.iter().enumerate() {
        let header = profile_header(groups, &index, p);
        *counts.entry(header.clone()).or_default() += 1;
        let group = members.entry(header).or_default();
        if show_hidden || !p.hidden || p.default {
            group.push(i);
        }
    }
    let mut sorted: Vec<_> = (0..groups.len()).collect();
    sorted.sort_by_cached_key(|&i| groups[i].name.to_lowercase());
    let mut children = vec![Vec::new(); groups.len()];
    let mut roots = Vec::new();
    for &i in &sorted {
        if let Some(parent) = index.parent(&groups[i]) {
            children[parent].push(i);
        } else {
            roots.push(i);
        }
    }
    let shown = shown_groups(groups, &children, &members, &counts, show_hidden);
    let mut visited = vec![false; groups.len()];
    for root in roots.into_iter().chain(sorted) {
        let mut pending = vec![(root, 0)];
        while let Some((i, depth)) = pending.pop() {
            if std::mem::replace(&mut visited[i], true) {
                continue;
            }
            let header = Header::Group(group_key(&groups[i]).into());
            let profiles = members.remove(&header).unwrap_or_default();
            if !shown[i] {
                continue;
            }
            rows.push(TreeRow { kind: TreeKind::Header(header), depth });
            rows.extend(profiles.into_iter().map(|i| TreeRow { kind: TreeKind::Profile(i), depth: depth + 1 }));
            pending.extend(children[i].iter().rev().map(|&child| (child, depth + 1)));
        }
    }
    let mut undeclared: Vec<_> = members.keys().filter(|header| matches!(header, Header::Group(_)) && header.group_index(groups).is_none()).cloned().collect();
    undeclared.sort_by_cached_key(|header| header.label(groups).to_lowercase());
    for header in undeclared {
        let Some(profiles) = members.remove(&header).filter(|profiles| !profiles.is_empty()) else { continue };
        rows.push(TreeRow { kind: TreeKind::Header(header), depth: 0 });
        rows.extend(profiles.into_iter().map(|i| TreeRow { kind: TreeKind::Profile(i), depth: 1 }));
    }
    rows.push(TreeRow { kind: TreeKind::NewGroup, depth: 0 });
    for header in std::iter::once(Header::Ungrouped).chain(BuiltinSource::ALL.map(Header::Source)) {
        let ungrouped = header == Header::Ungrouped;
        if let Some(profiles) = members.remove(&header).filter(|profiles| ungrouped || !profiles.is_empty()) {
            rows.push(TreeRow { kind: TreeKind::Header(header), depth: 0 });
            rows.extend(profiles.into_iter().map(|i| TreeRow { kind: TreeKind::Profile(i), depth: 1 }));
        } else if ungrouped {
            rows.push(TreeRow { kind: TreeKind::Header(header), depth: 0 });
        }
        if ungrouped {
            rows.push(TreeRow { kind: TreeKind::NewProfile, depth: 0 });
        }
    }
    rows.push(TreeRow { kind: TreeKind::DefaultsHeader, depth: 0 });
    rows.extend(KINDS.map(|key| TreeRow { kind: TreeKind::Defaults(key), depth: 1 }));
    if query.trim().is_empty() {
        let mut hidden_below = None;
        rows.retain(|row| {
            if hidden_below.is_some_and(|depth| depth < row.depth) {
                return false;
            }
            hidden_below = match &row.kind {
                TreeKind::Header(header) if collapsed.contains(header) => Some(row.depth),
                _ => None,
            };
            true
        });
    } else {
        let mut ancestors = Vec::new();
        let mut matched = vec![false; rows.len()];
        for (i, row) in rows.iter().enumerate() {
            ancestors.truncate(row.depth);
            let text = match &row.kind {
                TreeKind::Header(h) => h.label(groups).to_owned(),
                TreeKind::Profile(k) => {
                    let p = &profiles[*k];
                    format!("shell {} {} {} {}", p.name, p.id, p.detail, p.group.as_deref().unwrap_or_default())
                }
                TreeKind::NewGroup => format!("New group {}", t("New group")),
                TreeKind::NewProfile => format!("New profile add create {} {}", t("New profile"), t("Create")),
                TreeKind::DefaultsHeader => format!("Defaults for each type {}", t("Defaults for each type")),
                TreeKind::Defaults(kind) => format!("{kind} {} {}", kind_label(kind), t("Defaults for each type")),
            };
            if found(&format!("Profiles {} {text}", t("Profiles")), query) {
                matched[i] = true;
                for &parent in &ancestors {
                    matched[parent] = true;
                }
            }
            if matches!(row.kind, TreeKind::Header(_) | TreeKind::DefaultsHeader) {
                ancestors.push(i);
            }
        }
        rows = rows.into_iter().zip(matched).filter_map(|(row, keep)| keep.then_some(row)).collect();
    }
    rows
}

pub(crate) fn reveal_profile(id: &str, groups: &[ProfileGroup], profiles: &[ProfileRow], collapsed: &mut BTreeSet<Header>) -> bool {
    if collapsed.is_empty() { return false; }
    let Some(index) = profiles.iter().position(|p| p.id == id) else { return false };
    let mut ancestors = Vec::new();
    for row in tree(groups, profiles, &BTreeSet::new(), "", true) {
        ancestors.truncate(row.depth);
        match row.kind {
            TreeKind::Header(h) => ancestors.push(h),
            TreeKind::Profile(i) if i == index => {
                let count = collapsed.len();
                for h in &ancestors { collapsed.remove(h); }
                return collapsed.len() != count;
            }
            _ => {}
        }
    }
    false
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChoiceMenu {
    pub options: Vec<(String, String)>,
    pub index: usize,
    pub first: usize,
}

impl ChoiceMenu {
    fn new(options: Vec<(String, String)>, value: &str) -> Self {
        let index = options.iter().position(|(key, _)| key == value).unwrap_or(0);
        Self { options, index, first: index.saturating_sub(3) }
    }

    fn step(&mut self, delta: isize, visible: usize) {
        self.index = self.index.saturating_add_signed(delta).min(self.options.len() - 1);
        self.first = self.first.min(self.index).max((self.index + 1).saturating_sub(visible));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GroupEditor {
    pub original: Option<usize>,
    source: Option<ProfileGroup>,
    pub fields: [String; 4],
    pub defaults: BTreeMap<String, ProfileDefaults>,
    pub focus: usize,
    pub error: String,
    pub choice: Option<ChoiceMenu>,
}

impl GroupEditor {
    pub(crate) fn new(original: Option<usize>, groups: &[ProfileGroup]) -> Self {
        let group = original.and_then(|i| groups.get(i));
        let parent = group.and_then(|g| g.parent.as_deref());
        let parent = parent.and_then(|key| resolve(groups, key)).map(|i| group_key(&groups[i])).or(parent);
        Self {
            original,
            source: group.cloned(),
            fields: [group.map_or("", |g| &g.name), parent.unwrap_or_default(), group.and_then(|g| g.color.as_deref()).unwrap_or_default(), group.and_then(|g| g.icon.as_deref()).unwrap_or_default()].map(str::to_owned),
            defaults: group.map(|g| g.defaults.clone()).unwrap_or_default(),
            focus: 0,
            error: String::new(),
            choice: None,
        }
    }

    pub(crate) fn parent_choices(&self, groups: &[ProfileGroup]) -> Vec<(String, String)> {
        let indices = crate::group_index::Index::new(groups).choices(groups, self.original);
        let mut choices: Vec<_> = indices.into_iter().map(|i| (group_key(&groups[i]).to_owned(), groups[i].name.clone())).collect();
        choices.insert(0, (String::new(), t("No parent group").into()));
        choices
    }

    pub(crate) fn parent_label<'a>(&'a self, groups: &'a [ProfileGroup]) -> &'a str {
        if self.fields[1].is_empty() { t("No parent group") } else { resolve(groups, &self.fields[1]).map_or(&self.fields[1], |i| &groups[i].name) }
    }

    fn open_parent_choice(&mut self, groups: &[ProfileGroup]) {
        self.choice = Some(ChoiceMenu::new(self.parent_choices(groups), &self.fields[1]));
    }

    pub(crate) fn cycle_parent(&mut self, groups: &[ProfileGroup], step: isize) {
        let choices = crate::group_index::Index::new(groups).choices(groups, self.original);
        let at = choices.iter().position(|&i| group_key(&groups[i]) == self.fields[1]).map_or(0, |i| i + 1);
        let next = (at as isize + step).rem_euclid(choices.len() as isize + 1) as usize;
        self.fields[1].clear();
        if next > 0 { self.fields[1].push_str(group_key(&groups[choices[next - 1]])); }
        self.error.clear();
    }

    pub(crate) fn save(&self, config: &mut Config) -> Result<usize, String> {
        let groups = &mut config.groups;
        if self.original.is_some_and(|i| self.source.is_none() || groups.get(i) != self.source.as_ref()) {
            return Err(t("This group has changed").into());
        }
        let [name, parent, color, icon] = self.fields.each_ref().map(|v| v.trim());
        if name.is_empty() {
            return Err(t("The group needs a name").into());
        }
        if groups.iter().enumerate().any(|(i, g)| Some(i) != self.original && (g.name.eq_ignore_ascii_case(name) || g.id == name)) {
            return Err(t("A group with this name already exists").into());
        }
        if !color.is_empty() && !color.strip_prefix('#').is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err(t("Enter a color as #RRGGBB").into());
        }
        if !parent.is_empty() {
            let Some(i) = resolve(groups, parent) else { return Err(t("Choose an existing parent group").into()) };
            if !can_parent(groups, self.original, i) {
                return Err(t("This parent would create a group cycle").into());
            }
        }
        let id = self.original.map(|i| groups[i].id.clone()).unwrap_or_else(|| {
            let base = format!("group:{name}");
            if resolve(groups, &base).is_none() { return base; }
            (2..).map(|i| format!("{base}:{i}")).find(|id| resolve(groups, id).is_none()).unwrap()
        });
        let value = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        let group = ProfileGroup { id, name: name.into(), parent: value(parent), icon: value(icon), color: value(color), defaults: self.defaults.clone() };
        if let Some(i) = self.original {
            if groups[i].name != name {
                for p in &mut config.profiles {
                    if p.group.as_deref().map(str::trim) == Some(groups[i].name.as_str()) {
                        p.group = Some(name.into());
                    }
                }
                let children = group_children(groups, i);
                for child in children {
                    groups[child].parent = Some(group_key(&group).into());
                }
            }
            groups[i] = group;
            Ok(i)
        } else {
            groups.push(group);
            Ok(groups.len() - 1)
        }
    }
}

fn group_children(groups: &[ProfileGroup], parent: usize) -> Vec<usize> {
    groups.iter().enumerate().filter_map(|(i, g)| {
        (g.parent.as_deref().and_then(|key| resolve(groups, key)) == Some(parent)).then_some(i)
    }).collect()
}

pub(crate) fn delete_group(config: &mut Config, index: usize) {
    let Some(group) = config.groups.get(index) else { return };
    for profile in &mut config.profiles {
        if profile.group.as_deref().map(str::trim) == Some(group.name.as_str()) {
            profile.group = None;
        }
    }
    let parent = group.parent.as_ref().filter(|key| resolve(&config.groups, key).is_some_and(|i| can_parent(&config.groups, Some(index), i))).cloned();
    for child in group_children(&config.groups, index) {
        config.groups[child].parent.clone_from(&parent);
    }
    config.groups.remove(index);
}

#[cfg(test)]
#[path = "../test/profiles_page.rs"]
mod tests;
