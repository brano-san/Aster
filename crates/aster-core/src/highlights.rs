use crate::app::{App, TOAST};
use crate::i18n::{t, tf};
use crate::notices::Toast;
use aster_vt::{Rgb, Terminal};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct HighlightRule {
    pub pattern: String,
    pub color: String,
    pub collect: bool,
    pub notify: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Rule {
    regex: regex::Regex,
    pub(crate) color: Rgb,
    collect: bool,
    notify: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Highlight {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub color: Rgb,
}

pub(crate) fn compile(rules: &[HighlightRule]) -> (Vec<Rule>, Vec<String>) {
    let mut compiled = Vec::new();
    let mut errors = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        let number = (index + 1).to_string();
        let Some(color) = aster_vt::schemes::parse_hex(rule.color.trim()).filter(|_| rule.color.trim().starts_with('#')) else {
            errors.push(tf("Highlight rule {number}: enter the color as #RRGGBB", &[("number", &number)]));
            continue;
        };
        match regex::Regex::new(&rule.pattern) {
            Ok(regex) if !rule.pattern.is_empty() && !regex.is_match("") => compiled.push(Rule { regex, color, collect: rule.collect, notify: rule.notify }),
            Ok(_) => errors.push(tf("Highlight rule {number}: the pattern matches empty text", &[("number", &number)])),
            Err(error) => errors.push(tf("Highlight rule {number}: {error}", &[("number", &number), ("error", &error.to_string())])),
        }
    }
    (compiled, errors)
}

pub(crate) fn line_matches<'a>(rules: impl IntoIterator<Item = &'a Rule>, text: &str) -> Vec<(usize, usize, Rgb)> {
    let mut spans: Vec<(usize, usize, Rgb)> = Vec::new();
    for rule in rules {
        for found in rule.regex.find_iter(text) {
            let start = text[..found.start()].chars().count();
            let end = start + found.as_str().chars().count();
            if end > start && !spans.iter().any(|&(s, e, _)| start < e && s < end) {
                spans.push((start, end, rule.color));
            }
        }
    }
    spans.sort_unstable_by_key(|&(start, ..)| start);
    spans
}

pub(crate) fn visible<'a>(terminal: &Terminal, rules: impl IntoIterator<Item = &'a Rule> + Clone) -> Vec<Highlight> {
    if rules.clone().into_iter().next().is_none() { return Vec::new(); }
    let mut out = Vec::new();
    for line in terminal.visible_logical_lines() {
        for (start, end, color) in line_matches(rules.clone(), &line.text) {
            for (row, first, last) in crate::links::segments(&line.cells, start, end) {
                out.push(Highlight { line: row, start: first, end: last, color });
            }
        }
    }
    out
}

#[derive(Default)]
pub(crate) struct Cache {
    key: Option<(u64, usize, aster_vt::Size, u64)>,
    spans: Vec<Highlight>,
}

impl Cache {
    pub(crate) fn visible<'a>(&mut self, terminal: &Terminal, generation: u64, rules: impl IntoIterator<Item = &'a Rule> + Clone) -> &[Highlight] {
        let key = (terminal.seq(), terminal.display_offset(), terminal.size(), generation);
        if self.key != Some(key) {
            self.spans = visible(terminal, rules);
            self.key = Some(key);
        }
        &self.spans
    }
}

pub(crate) fn combined_pattern<'a>(rules: impl IntoIterator<Item = &'a HighlightRule>) -> Option<String> {
    let parts: Vec<String> = rules.into_iter().filter(|rule| !rule.pattern.is_empty() && regex::Regex::new(&rule.pattern).is_ok()).map(|rule| format!("(?:{})", rule.pattern)).collect();
    (!parts.is_empty()).then(|| parts.join("|"))
}

pub(crate) fn watcher(global: &[Rule], profile: &[Rule], id: &str) -> Option<aster_vt::matched_lines::Matcher> {
    use std::sync::Arc;
    let watched: Vec<_> = [("", global), (id, profile)].into_iter().flat_map(|(scope, rules)| {
        rules.iter().enumerate().filter(|(_, rule)| rule.notify || rule.collect).map(move |(i, rule)| {
            (Arc::<str>::from(format!("{scope}/{i}/{}", rule.regex.as_str())), rule.clone())
        })
    }).collect();
    if watched.is_empty() { return None; }
    Some(Arc::new(move |text| {
        watched.iter().flat_map(|(key, rule)| rule.regex.find_iter(text).map(move |hit| aster_vt::matched_lines::Hit {
            rule: key.clone(), start: hit.start(), collect: rule.collect, notify: rule.notify,
        })).collect()
    }))
}

impl App {
    pub(crate) fn matched_picks(&self, pane: crate::panes::PaneId) -> Vec<crate::overlay::Pick> {
        let Some(p) = self.panes.get(&pane) else { return Vec::new() };
        p.terminal.lock().collected_lines().rev().map(|line| crate::overlay::Pick {
            label: line.text.to_string(), value: line.id.to_string(),
            hint: crate::ssh_status::ago(line.time.elapsed().unwrap_or_default()), ..Default::default()
        }).collect()
    }

    pub(crate) fn reveal_collected(&mut self, pane: crate::panes::PaneId, value: &str) {
        let visible = value.parse().ok().zip(self.terminal(pane)).is_some_and(|(id, t)| t.lock().reveal_collected_line(id));
        if visible { self.focus_pane(pane); } else { self.highlight_notice(t("No longer in the buffer")); }
    }

    pub(crate) fn poll_match_notifications(&mut self, now: std::time::Instant) {
        let global = self.highlight_rules.iter().any(|rule| rule.notify);
        let notifies = |pane: &crate::app::Pane| global || pane.highlight_rules.iter().any(|rule| rule.notify);
        if !self.panes.values().any(notifies) && self.match_notifications.is_empty() { return; }
        let foreground = self.tabs.get(self.active).map(|tab| tab.key);
        let mut pending = Vec::new();
        for tab in self.all_tabs() {
            tab.root.any_pane(|id| {
                let Some(pane) = self.panes.get(&id).filter(|pane| notifies(pane)) else { return false };
                let notices = pane.terminal.lock().take_match_notifications();
                if Some(tab.key) != foreground && !pane.profile.private {
                    pending.extend(notices.into_iter().map(|(rule, text)| (tab.key, rule, text)));
                }
                false
            });
        }
        self.match_notifications.retain(|_, last| now.saturating_duration_since(*last).as_secs() < 10);
        for (tab, rule, text) in pending {
            if let std::collections::hash_map::Entry::Vacant(slot) = self.match_notifications.entry(rule) {
                slot.insert(now);
                self.notify_tab(tab, t("Highlighted text"), None, Some(&text));
            }
        }
    }

    pub(crate) fn compile_highlights(&mut self) {
        let (rules, mut errors) = compile(&self.config.highlights);
        for pane in self.panes.values_mut() {
            let profile = self.config.profiles.iter().find(|p| p.id == pane.profile.id).unwrap_or(&pane.profile);
            let (compiled, invalid) = compile(&profile.highlights);
            pane.terminal.lock().watch_lines(watcher(&rules, &compiled, &profile.id));
            pane.highlight_rules = compiled;
            errors.extend(invalid);
        }
        self.highlight_rules = rules;
        self.highlight_generation += 1;
        if let Some(error) = errors.first() {
            self.tab_toast = Some(Toast::new(error.clone(), self.clock(), TOAST, false));
            self.dirty = true;
        }
    }

    pub(crate) fn jump_highlight(&mut self, older: bool) {
        let Some(pane) = self.focused_pane().and_then(|id| self.panes.get(&id)) else { return };
        let profile = self.config.profiles.iter().find(|p| p.id == pane.profile.id).unwrap_or(&pane.profile);
        let Some(pattern) = combined_pattern(self.config.highlights.iter().chain(&profile.highlights)) else {
            return self.highlight_notice(t("No highlight rules are set up"));
        };
        let Some(terminal) = self.focused_terminal() else { return };
        let options = aster_vt::search::SearchOptions { regex: true, case_sensitive: true, whole_word: false };
        let Ok(mut regex) = aster_vt::search::compile(&pattern, options) else { return };
        let mut terminal = terminal.lock();
        let rows = terminal.size().rows as i32;
        let center = rows / 2 - terminal.display_offset() as i32;
        let hit = if older {
            let mut found = None;
            let mut to = center - 1;
            while found.is_none() && to > -(terminal.history() as i32) - 1 {
                let from = to - 2000;
                found = terminal.buffer_matches(&mut regex, from, to, usize::MAX, None).pop();
                to = from - 1;
            }
            found
        } else {
            terminal.buffer_matches(&mut regex, center + 1, rows, 1, None).pop()
        };
        let revealed = hit.is_some_and(|hit| terminal.reveal_buffer_match(&hit, None));
        drop(terminal);
        if revealed {
            self.dirty = true;
        } else {
            self.highlight_notice(t("No more highlighted text in this direction"));
        }
    }

    pub(crate) fn highlight_notice(&mut self, message: &str) {
        self.tab_toast = Some(Toast::new(message.to_owned(), self.clock(), TOAST, false));
        self.dirty = true;
    }
}

impl crate::config::Config {
    pub fn highlight_errors(&self) -> Vec<String> {
        let (_, mut errors) = compile(&self.highlights);
        for profile in &self.profiles {
            errors.extend(compile(&profile.highlights).1.into_iter().map(|message| format!("{}: {message}", profile.name)));
        }
        errors
    }
}

#[cfg(test)]
#[path = "../test/highlights.rs"]
mod tests;
