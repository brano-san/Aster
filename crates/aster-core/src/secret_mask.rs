use regex::{Regex, RegexSet};
use std::ops::Range;

const PATTERNS: &[&str] = &[
    r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b",
    r"\bgh[pousr]_[A-Za-z0-9]{36,}",
    r"\bgithub_pat_[A-Za-z0-9_]{60,}",
    r"\bglpat-[A-Za-z0-9_-]{20,}",
    r"\bxox[abprs]-[A-Za-z0-9-]{10,}",
    r"\b[sr]k_(?:live|test)_[A-Za-z0-9]{20,}",
    r"\bsk-(?:ant-)?[A-Za-z0-9_-]{20,}",
    r"\bAIza[0-9A-Za-z_-]{35}",
    r"\beyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+",
    r#"(?i)\b(?:[a-z0-9]+[_-])*(?:password|passwd|token|secret|api[_-]?key)\s*=\s*(?:"(?P<double>[^"]*)"|'(?P<single>[^']*)'|(?P<bare>[^\s&#;,'"<>]+))"#,
];

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct PemState(bool);

impl PemState {
    pub fn observe(&mut self, line: &str) -> Option<Range<usize>> {
        let trimmed = line.trim();
        let boundary = |marker| trimmed.strip_prefix(marker).and_then(|s| s.strip_suffix("PRIVATE KEY-----"))
            .is_some_and(|kind| kind.bytes().all(|b| b.is_ascii_uppercase() || b == b' '));
        if boundary("-----BEGIN ") {
            self.0 = true;
        } else if self.0 && boundary("-----END ") {
            self.0 = false;
        } else if !self.0 || trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'+' | b'=')) {
            return None;
        }
        let start = line.len() - line.trim_start().len();
        Some(start..start + trimmed.len())
    }
}

#[derive(Debug)]
pub struct Patterns {
    set: RegexSet,
    rules: Vec<Regex>,
}

impl Patterns {
    pub fn compile(user: &[String]) -> (Self, Vec<usize>) {
        let mut rules: Vec<_> = PATTERNS.iter().map(|pattern| Regex::new(pattern).unwrap()).collect();
        let mut invalid = Vec::new();
        for (index, pattern) in user.iter().enumerate() {
            match Regex::new(pattern) {
                Ok(rule) => rules.push(rule),
                Err(_) => invalid.push(index),
            }
        }
        let set = match RegexSet::new(rules.iter().map(Regex::as_str)) {
            Ok(set) => set,
            Err(_) => {
                rules.truncate(PATTERNS.len());
                invalid.clear();
                let mut set = RegexSet::new(PATTERNS).unwrap();
                for (index, pattern) in user.iter().enumerate() {
                    if let Ok((rule, next)) = Regex::new(pattern).and_then(|rule|
                        RegexSet::new(rules.iter().map(Regex::as_str).chain([pattern.as_str()])).map(|next| (rule, next))) {
                        rules.push(rule);
                        set = next;
                    } else { invalid.push(index); }
                }
                set
            }
        };
        (Self { set, rules }, invalid)
    }

    pub fn spans(&self, line: &str, pem: &mut PemState) -> Vec<Range<usize>> {
        let mut spans: Vec<_> = pem.observe(line).into_iter().collect();
        for index in self.set.matches(line) {
            let rule = &self.rules[index];
            if index == PATTERNS.len() - 1 {
                for captures in rule.captures_iter(line) {
                    if let Some(value) = ["double", "single", "bare"].iter().find_map(|name| captures.name(name)).filter(|m| !m.is_empty()) {
                        spans.push(value.range());
                    }
                }
            } else {
                spans.extend(rule.find_iter(line).filter(|m| !m.is_empty()).map(|m| m.range()));
            }
        }
        Self::merge(spans)
    }

    fn merge(mut spans: Vec<Range<usize>>) -> Vec<Range<usize>> {
        spans.sort_unstable_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(spans.len());
        for range in spans {
            if let Some(last) = merged.last_mut().filter(|last| range.start < last.end) {
                last.end = last.end.max(range.end);
            } else { merged.push(range); }
        }
        merged
    }

    pub fn stream_spans(&self, line: &str, pem: &mut PemState) -> Vec<Range<usize>> {
        if !line.as_bytes().contains(&27) { return self.spans(line, pem); }
        static ESCAPES: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[@-_])").unwrap());
        let mut raw_pem = *pem;
        let mut spans = self.spans(line, &mut raw_pem);
        let mut plain = String::new();
        let mut offsets = Vec::new();
        let mut last = 0;
        for escape in ESCAPES.find_iter(line) {
            plain.push_str(&line[last..escape.start()]);
            offsets.extend(last..escape.start());
            last = escape.end();
        }
        plain.push_str(&line[last..]);
        offsets.extend(last..line.len());
        spans.extend(self.spans(&plain, pem).into_iter().map(|range| offsets[range.start]..offsets[range.end - 1] + 1));
        Self::merge(spans)
    }

    pub fn redact_line(&self, line: &str, pem: &mut PemState) -> String {
        let mut result = String::new();
        let mut last = 0;
        for range in self.spans(line, pem) {
            result.push_str(&line[last..range.start]);
            result.push_str("[redacted]");
            last = range.end;
        }
        result.push_str(&line[last..]);
        result
    }

    pub fn redact(&self, text: &str) -> String {
        let mut pem = PemState::default();
        text.split('\n').map(|line| self.redact_line(line, &mut pem)).collect::<Vec<_>>().join("\n")
    }

    pub fn write_redacted(&self, mut source: impl std::io::BufRead, mut output: impl std::io::Write) -> std::io::Result<()> {
        let mut line = String::new();
        let mut pem = PemState::default();
        while source.read_line(&mut line)? != 0 {
            let body = line.trim_end_matches(['\r', '\n']);
            output.write_all(self.redact_line(body, &mut pem).as_bytes())?;
            output.write_all(&line.as_bytes()[body.len()..])?;
            line.clear();
        }
        Ok(())
    }

    pub(crate) fn selection(&self, vt: &aster_vt::Terminal) -> SelectionMask {
        let mut masked = SelectionMask::default();
        let mut row = vt.buffer_lines().0;
        let mut pem = PemState::default();
        let mut line = None;
        let mut spans = Vec::new();
        let mut previous = None;
        vt.selected_cells_at(|entry| {
            let Some((point, _)) = entry else { previous = None; return };
            if row <= point.line.0 {
                while let Some(next) = vt.logical_line_at(row) {
                    row = next.last + 1;
                    if row > point.line.0 {
                        spans = self.spans(&next.text, &mut pem);
                        line = Some(next);
                        break;
                    }
                    pem.observe(&next.text);
                }
            }
            let Some(logical) = &line else { return };
            let coordinate = (point.line.0, point.column.0);
            let cell = logical.cells.binary_search_by_key(&coordinate, |cell| (cell.row, cell.columns.start))
                .ok().map(|index| &logical.cells[index]);
            let hit = cell.and_then(|cell| {
                if cell.private { return Some((logical.first, usize::MAX)); }
                let i = spans.partition_point(|range| range.end <= cell.bytes.start);
                spans.get(i).filter(|range| range.start < cell.bytes.end).map(|range| (logical.first, range.start))
            });
            if let Some(id) = hit { masked.0.insert(coordinate, previous != Some(id)); }
            previous = hit;
        });
        masked
    }

    pub(crate) fn fragment(&self, vt: &aster_vt::Terminal, visible: usize, column: usize, text: &str) -> String {
        let row = vt.viewport_point(visible, column).line.0;
        let mut at = vt.buffer_lines().0;
        let mut pem = PemState::default();
        while let Some(line) = vt.logical_line_at(at) {
            if line.last < row { pem.observe(&line.text); at = line.last + 1; continue; }
            let Some(cell) = line.cells.iter().find(|c| c.row == row && c.columns.contains(&column)) else { break };
            if cell.private { return "[redacted]".into(); }
            let start = cell.bytes.start;
            if !line.text[start..].starts_with(text) { break; }
            let end = start + text.len();
            let mut last = start;
            let mut result = String::new();
            for hit in self.spans(&line.text, &mut pem).into_iter().filter(|hit| hit.start < end && hit.end > start) {
                result.push_str(&line.text[last..hit.start.max(start)]);
                result.push_str("[redacted]");
                last = hit.end.min(end);
            }
            result.push_str(&line.text[last..end]);
            return result;
        }
        self.redact(text)
    }
}

#[derive(Default)]
pub(crate) struct SelectionMask(std::collections::BTreeMap<(i32, usize), bool>);

impl SelectionMask {
    pub(crate) fn replacement(&self, point: aster_vt::Point) -> Option<&'static str> {
        self.0.get(&(point.line.0, point.column.0)).map(|start| if *start { "[redacted]" } else { "" })
    }

    pub(crate) fn text(&self, vt: &aster_vt::Terminal) -> Option<String> {
        if self.0.is_empty() { return vt.selection_text(); }
        let mut text = String::new();
        vt.selected_cells_at(|entry| match entry {
            None => text.push('\n'),
            Some((point, cell)) => match self.replacement(point) {
                Some(replacement) => text.push_str(replacement),
                None => {
                    text.push(cell.c);
                    if let Some(extra) = cell.zerowidth() { text.extend(extra); }
                }
            }
        });
        Some(text)
    }
}

impl crate::app::App {
    pub(crate) fn toggle_secret_mask(&mut self) {
        use crate::config::MaskSecrets;
        let value = match (self.config.privacy.mask_secrets, self.last_mask_mode) {
            (MaskSecrets::Off, MaskSecrets::CopiesAndExports) => "copies-and-exports",
            (MaskSecrets::Off, _) => "screen-and-copies",
            _ => "off",
        };
        self.apply_setting("privacy.mask-secrets", value.into());
    }

    pub(crate) fn secret_at(&mut self, x: f32, y: f32) -> Option<String> {
        if self.config.privacy.mask_secrets != crate::config::MaskSecrets::ScreenAndCopies { return None; }
        let (pane, rect) = self.pane_at(x, y)?;
        let inner = crate::view::pane_inner_with(self.pane_terminal_rect(pane, rect), self.ui(), &self.config.terminal);
        if !inner.contains(x, y) || self.file_viewers.contains_key(&pane) || self.git_views.contains_key(&pane) { return None; }
        let (line, col, _) = self.cell_at(pane, rect, x, y);
        let state = self.panes.get_mut(&pane)?;
        let terminal = self.rewind.as_ref().filter(|v| v.pane == pane).map_or(&state.terminal, |v| &v.screen);
        let mut vt = terminal.lock();
        let generations = vt.row_generations().to_vec();
        state.screen_mask.update(&mut vt, self.secret_patterns.as_ref()?, &generations);
        state.screen_mask.row(line).iter().find(|hit| hit.columns.contains(&col)).map(|hit| hit.value.to_string())
    }

    pub(crate) fn selection_mask(&self, terminal: &aster_vt::Terminal) -> SelectionMask {
        self.secret_patterns.as_ref().map_or_else(Default::default, |patterns| patterns.selection(terminal))
    }

    pub(crate) fn redact_output(&self, text: String) -> String {
        match &self.secret_patterns { Some(patterns) => patterns.redact(&text), None => text }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CellSecret {
    pub columns: Range<usize>,
    pub value: std::sync::Arc<str>,
}

struct ScreenLine {
    before: PemState,
    after: PemState,
    generations: Vec<u64>,
    text: String,
    spans: Vec<Range<usize>>,
    height: usize,
    cells: Vec<Vec<CellSecret>>,
}

#[derive(Default)]
pub(crate) struct Screen {
    lines: std::collections::BTreeMap<i64, ScreenLine>,
    history: std::collections::BTreeMap<i64, PemState>,
    view: i64,
    identity: Option<(u64, bool, usize, usize)>,
    output: u64,
    sticky: Option<(String, String)>,
}

impl Screen {
    pub(crate) fn sticky_text(&mut self, command: &str, patterns: &Patterns) -> &str {
        if self.sticky.as_ref().is_none_or(|(last, _)| last != command) {
            let command = command.to_owned();
            let mut display = String::new();
            let mut last = 0;
            for hit in patterns.spans(&command, &mut PemState::default()) {
                display.push_str(&command[last..hit.start]);
                display.extend(std::iter::repeat_n('•', command[hit.clone()].chars().count()));
                last = hit.end;
            }
            display.push_str(&command[last..]);
            self.sticky = Some((command, display));
        }
        &self.sticky.as_ref().unwrap().1
    }

    fn pem_before(&mut self, vt: &aster_vt::Terminal, first: i32, offset: i64) -> PemState {
        let oldest = offset + i64::from(vt.buffer_lines().0);
        let target = offset + i64::from(first);
        let mut row = oldest;
        let mut pem = PemState::default();
        if let Some((&at, &state)) = self.history.range(..=target).next_back() {
            row = at.max(oldest);
            pem = state;
        }
        self.history = self.history.split_off(&oldest);
        while row < target {
            let Some(line) = vt.logical_line_at((row - offset) as i32) else { break };
            pem.observe(&line.text);
            row = offset + i64::from(line.last) + 1;
            if row % 128 == 0 { self.history.insert(row, pem); }
        }
        self.history.insert(target, pem);
        pem
    }

    pub(crate) fn update(&mut self, vt: &mut aster_vt::Terminal, patterns: &Patterns, generations: &[u64]) {
        let (epoch, offset) = vt.history_coordinates();
        let top = -(vt.display_offset() as i32);
        let bottom = top + vt.size().rows as i32;
        let identity = (epoch, vt.mode().contains(aster_vt::TermMode::ALT_SCREEN), vt.size().cols, vt.size().rows);
        if self.identity != Some(identity) { self.history.clear(); self.lines.clear(); self.identity = Some(identity); }
        self.view = offset + i64::from(top);
        let mut row = vt.logical_start(top);
        let mut pem = self.pem_before(vt, row, offset);
        let mut previous = std::mem::take(&mut self.lines);
        while row < bottom {
            let key = offset + i64::from(row);
            let mut cached = previous.remove(&key);
            let valid = cached.as_ref().is_some_and(|entry| {
                let end = row + entry.height as i32;
                let slice = &generations[(row.max(top)-top) as usize..(end.clamp(top,bottom)-top) as usize];
                entry.before == pem && entry.generations == slice && ((row >= top && end < bottom) || self.output == vt.output_seq())
            });
            if !valid {
                let Some(line) = vt.logical_line_at(row) else { break };
                let height = (line.last - line.first + 1) as usize;
                let gens = generations[(row.max(top)-top) as usize..(line.last.min(bottom-1)-top+1) as usize].to_vec();
                let before = pem;
                let spans = if let Some(entry) = cached.take().filter(|e| e.before == pem && e.text == line.text) {
                    pem = entry.after;
                    entry.spans
                } else { patterns.spans(&line.text, &mut pem) };
                let mut cells = vec![Vec::<CellSecret>::new(); height];
                for range in &spans {
                    let value: std::sync::Arc<str> = line.text[range.clone()].into();
                    let start = line.cells.partition_point(|cell| cell.bytes.end <= range.start);
                    for cell in line.cells[start..].iter().take_while(|cell| cell.bytes.start < range.end) {
                        let hits = &mut cells[(cell.row-row) as usize];
                        if let Some(hit) = hits.last_mut().filter(|h| std::sync::Arc::ptr_eq(&h.value, &value) && h.columns.end == cell.columns.start) {
                            hit.columns.end = cell.columns.end;
                        } else { hits.push(CellSecret { columns: cell.columns.clone(), value: value.clone() }); }
                    }
                }
                cached = Some(ScreenLine { before, after: pem, text: line.text, height, generations: gens, cells, spans });
            }
            let entry = cached.unwrap();
            row += entry.height as i32;
            pem = entry.after;
            self.lines.insert(key, entry);
        }
        self.output = vt.output_seq();
    }

    pub(crate) fn row(&self, visible: usize) -> &[CellSecret] {
        let row = self.view + visible as i64;
        self.lines.range(..=row).next_back().and_then(|(&start, entry)| entry.cells.get((row-start) as usize)).map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
#[path = "../test/secret_mask.rs"]
mod tests;
