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
}

#[derive(Clone, Debug)]
pub(crate) struct Rule {
    regex: regex::Regex,
    pub(crate) color: Rgb,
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
            Ok(regex) if !rule.pattern.is_empty() && !regex.is_match("") => compiled.push(Rule { regex, color }),
            Ok(_) => errors.push(tf("Highlight rule {number}: the pattern matches empty text", &[("number", &number)])),
            Err(error) => errors.push(tf("Highlight rule {number}: {error}", &[("number", &number), ("error", &error.to_string())])),
        }
    }
    (compiled, errors)
}

pub(crate) fn line_matches(rules: &[Rule], text: &str) -> Vec<(usize, usize, Rgb)> {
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

pub(crate) fn visible(terminal: &Terminal, rules: &[Rule]) -> Vec<Highlight> {
    if rules.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for line in terminal.visible_logical_lines() {
        for (start, end, color) in line_matches(rules, &line.text) {
            for (row, first, last) in crate::links::segments(&line.cells, start, end) {
                out.push(Highlight { line: row, start: first, end: last, color });
            }
        }
    }
    out
}

pub(crate) fn combined_pattern(rules: &[HighlightRule]) -> Option<String> {
    let parts: Vec<String> = rules.iter().filter(|rule| !rule.pattern.is_empty() && regex::Regex::new(&rule.pattern).is_ok()).map(|rule| format!("(?:{})", rule.pattern)).collect();
    (!parts.is_empty()).then(|| parts.join("|"))
}

impl App {
    pub(crate) fn compile_highlights(&mut self) {
        let (rules, errors) = compile(&self.config.highlights);
        self.highlight_rules = rules;
        if let Some(error) = errors.first() {
            self.tab_toast = Some(Toast::new(error.clone(), self.clock(), TOAST, false));
            self.dirty = true;
        }
    }

    pub(crate) fn jump_highlight(&mut self, older: bool) {
        let Some(pattern) = combined_pattern(&self.config.highlights) else {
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

    fn highlight_notice(&mut self, message: &str) {
        self.tab_toast = Some(Toast::new(message.to_owned(), self.clock(), TOAST, false));
        self.dirty = true;
    }
}

#[cfg(test)]
#[path = "../test/highlights.rs"]
mod tests;
