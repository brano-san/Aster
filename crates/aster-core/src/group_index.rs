use crate::profile::ProfileGroup;
use std::collections::HashMap;

pub(crate) fn assigned(group: Option<&str>) -> Option<&str> {
    group.map(str::trim).filter(|name| !name.is_empty())
}

pub(crate) struct Paths<'a> {
    groups: &'a [ProfileGroup],
    index: Index<'a>,
    seen: Vec<bool>,
    path: Vec<usize>,
}

impl<'a> Paths<'a> {
    pub(crate) fn new(groups: &'a [ProfileGroup]) -> Self {
        Self { groups, index: Index::new(groups), seen: vec![false; groups.len()], path: Vec::new() }
    }

    pub(crate) fn name(&mut self, name: &str) -> String {
        let Some(mut at) = self.index.named(name) else { return name.to_owned() };
        let mut size = 0;
        while !self.seen[at] {
            self.seen[at] = true;
            self.path.push(at);
            let group = &self.groups[at];
            size += group.name.len();
            let Some(parent) = self.index.parent(group) else { break };
            at = parent;
        }
        let mut label = String::with_capacity(size + (self.path.len() - 1) * " › ".len());
        while let Some(i) = self.path.pop() {
            self.seen[i] = false;
            label.push_str(&self.groups[i].name);
            if !self.path.is_empty() { label.push_str(" › "); }
        }
        label
    }
}

pub(crate) struct Index<'a> {
    ids: HashMap<&'a str, usize>,
    names: HashMap<&'a str, usize>,
}

impl<'a> Index<'a> {
    pub(crate) fn new(groups: &'a [ProfileGroup]) -> Self {
        let mut ids = HashMap::with_capacity(groups.len());
        let mut names = HashMap::with_capacity(groups.len());
        for (i, group) in groups.iter().enumerate() {
            ids.entry(group.id.as_str()).or_insert(i);
            names.entry(group.name.as_str()).or_insert(i);
        }
        Self { ids, names }
    }

    pub(crate) fn named(&self, name: &str) -> Option<usize> {
        self.names.get(name).copied()
    }

    pub(crate) fn parent(&self, group: &ProfileGroup) -> Option<usize> {
        let key = group.parent.as_deref().filter(|v| !v.is_empty())?;
        #[cfg(test)]
        RESOLUTIONS.with(|calls| calls.set(calls.get() + 1));
        self.ids.get(key).copied().or_else(|| self.named(key))
    }

    pub(crate) fn choices(&self, groups: &[ProfileGroup], child: Option<usize>) -> Vec<usize> {
        #[derive(Clone, Copy)]
        enum State { New, Visiting, Done(bool) }
        let mut state = vec![State::New; groups.len()];
        if let Some(i) = child.filter(|&i| i < groups.len()) { state[i] = State::Done(false); }
        let mut path = Vec::new();
        for start in 0..groups.len() {
            if !matches!(state[start], State::New) { continue; }
            let mut at = start;
            let allowed = loop {
                match state[at] {
                    State::Done(allowed) => break allowed,
                    State::Visiting => break false,
                    State::New => {
                        path.push(at);
                        state[at] = State::Visiting;
                        let Some(next) = self.parent(&groups[at]) else { break true };
                        at = next;
                    }
                }
            };
            for i in path.drain(..) { state[i] = State::Done(allowed); }
        }
        let mut choices: Vec<_> = (0..groups.len()).filter(|&i| matches!(state[i], State::Done(true))).collect();
        choices.sort_by_cached_key(|&i| groups[i].name.to_lowercase());
        choices
    }
}

#[cfg(test)]
thread_local! { pub(crate) static RESOLUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
