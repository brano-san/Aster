use crate::app::App;
use crate::panes::PaneId;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Rule {
    pub folder: Option<String>,
    pub host: Option<String>,
    pub user_var: Option<String>,
    pub color: Option<String>,
    pub scheme: Option<String>,
}

enum Field { Folder, Host, Variable(String) }

pub(crate) struct Matcher {
    index: usize,
    field: Field,
    regex: Regex,
}

impl Rule {
    fn matcher(&self, index: usize) -> Result<Matcher, &'static str> {
        if self.color.is_none() && self.scheme.is_none() { return Err("expected color or scheme"); }
        if self.color.as_ref().is_some_and(|s| s.len() != 7 || aster_vt::schemes::parse_hex(s).is_none()) { return Err("invalid color"); }
        if self.scheme.as_ref().is_some_and(|s| s.trim().is_empty()) { return Err("empty scheme"); }
        let (field, glob, insensitive) = match (&self.folder, &self.host, &self.user_var) {
            (Some(s), None, None) => (Field::Folder, s.replace('\\', "/"), s.contains('\\') || s.as_bytes().get(1) == Some(&b':') || s.starts_with("//")),
            (None, Some(s), None) => (Field::Host, s.clone(), true),
            (None, None, Some(s)) => {
                let (name, pattern) = s.split_once('=').filter(|(k, _)| !k.is_empty()).ok_or("expected name=glob")?;
                (Field::Variable(name.into()), pattern.into(), false)
            }
            _ => return Err("expected one of folder, host or user-var"),
        };
        if glob.is_empty() || glob.len() > 4096 { return Err("invalid glob length"); }
        let folder = matches!(field, Field::Folder);
        let mut pattern = String::from(r"\A");
        let mut chars = if folder { glob.trim_end_matches('/') } else { &glob }.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '*' if folder && chars.next_if_eq(&'*').is_some() => {
                    if chars.next_if_eq(&'/').is_some() { pattern.push_str("(?:.*/)?"); } else { pattern.push_str(".*"); }
                }
                '*' => pattern.push_str(if folder { "[^/]*" } else { ".*" }),
                '?' => pattern.push_str(if folder { "[^/]" } else { "." }),
                _ => pattern.push_str(&regex::escape(&c.to_string())),
            }
        }
        if folder { pattern.push_str("(?:/.*)?"); }
        pattern.push_str(r"\z");
        let regex = RegexBuilder::new(&pattern).case_insensitive(insensitive).dot_matches_new_line(true).build().map_err(|_| "invalid glob")?;
        Ok(Matcher { index, field, regex })
    }

    pub fn error(&self) -> Option<&'static str> { self.matcher(0).err() }
}

pub(crate) fn compile(rules: &[Rule]) -> Vec<Matcher> {
    rules.iter().enumerate().filter_map(|(i, r)| r.matcher(i).ok()).collect()
}

impl Matcher {
    pub(crate) fn uses_folder(&self) -> bool { matches!(self.field, Field::Folder) }

    fn matches(&self, dir: Option<&str>, host: Option<&str>, vars: &BTreeMap<String, String>) -> bool {
        match &self.field {
            Field::Folder => dir.is_some_and(|s| if s.contains('\\') { self.regex.is_match(&s.replace('\\', "/")) } else { self.regex.is_match(s) }),
            Field::Host => host.is_some_and(|s| self.regex.is_match(s)),
            Field::Variable(name) => vars.get(name).is_some_and(|s| self.regex.is_match(s)),
        }
    }
}

#[derive(Default)]
pub(crate) struct PaneRules {
    generation: Option<u64>,
    pub(crate) index: Option<usize>,
    pub(crate) header: String,
    folder: Option<String>,
    pub(crate) ssh_host: Option<String>,
}

impl App {
    pub fn set_local_hostname(&mut self, hostname: Option<String>) {
        self.local_hostname = hostname;
        self.refresh_tab_rules(true);
    }

    pub(crate) fn refresh_tab_rules(&mut self, force: bool) {
        if !force && self.tab_matchers.is_empty() && self.config.terminal.header_user_vars.is_empty() { return; }
        for pane in self.panes.keys().copied().collect::<Vec<_>>() { self.refresh_pane_rule(pane, force); }
    }

    pub fn tab_folder_probed(&mut self, id: PaneId, pid: u32, dir: &str) {
        if self.panes.get(&id).is_some_and(|p| p.cwd_probe_pid() == Some(pid) && p.exited.is_none() && p.terminal.lock().reported_cwd().is_none()) {
            self.tab_folder_found(id, dir);
        }
    }

    pub(crate) fn tab_folder_found(&mut self, id: PaneId, dir: &str) {
        if self.tab_matchers.is_empty() { return; }
        let Some(p) = self.panes.get_mut(&id) else { return };
        if p.tab_rule.folder.as_deref() == Some(dir) { return; }
        p.tab_rule.folder = Some(dir.to_owned());
        self.refresh_pane_rule(id, true);
    }

    pub(crate) fn refresh_pane_rule(&mut self, id: PaneId, force: bool) {
        let Some(pane) = self.panes.get_mut(&id) else { return };
        let term = pane.terminal.lock();
        if !force && pane.tab_rule.generation == Some(term.context_generation()) { return; }
        pane.tab_rule.generation = Some(term.context_generation());
        let target = pane.profile.ssh.as_deref().and_then(crate::ssh::parse_target);
        let host = pane.tab_rule.ssh_host.as_deref().or_else(|| target.as_ref().map(|t| t.host.as_str())).or_else(|| {
            let name = term.cwd_host();
            (!name.is_empty() && !name.eq_ignore_ascii_case("localhost") && self.local_hostname.as_deref().is_none_or(|s| !name.eq_ignore_ascii_case(s))).then_some(name)
        });
        let dir = term.reported_cwd().or(pane.tab_rule.folder.as_deref()).or(term.cwd()).or(pane.profile.cwd.as_deref());
        let index = self.tab_matchers.iter().find(|r| r.matches(dir, host, term.user_vars())).map(|r| r.index);
        pane.tab_rule.header = self.config.terminal.header_user_vars.iter().filter_map(|key| {
            let value = term.user_vars().get(key)?;
            let value: String = value.chars().filter(|c| !c.is_control()).take(256).collect();
            Some(format!("{key}={value}"))
        }).collect::<Vec<_>>().join(" · ");
        drop(term);
        if pane.tab_rule.index != index || force {
            pane.tab_rule.index = index;
            let palette = self.pane_palette(id);
            self.panes[&id].terminal.lock().set_palette(palette);
        }
        self.dirty = true;
    }
}

#[cfg(test)]
#[path = "../test/tab_rules.rs"]
mod tests;
