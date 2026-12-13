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
    r#"(?i)[?&](?:token|key|secret|password|sig|signature|access_token)=(?P<query>[^\s&#"'<>]+)"#,
    r#"(?i)\b(?:[a-z0-9]+[_-])*(?:password|passwd|token|secret|api[_-]?key)\s*=\s*(?:"(?P<double>[^"]*)"|'(?P<single>[^']*)'|(?P<bare>[^\s&#;,'"<>]+))"#,
];

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct PemState(bool);

const SCAN_LIMIT: usize = 2000;
const CHECKPOINT_INTERVAL: usize = 128;

fn scan_history(vt: &aster_vt::Terminal, target: i32, budget: usize, mut record: impl FnMut(i32, bool)) -> Option<PemState> {
    let (mut row, inside) = vt.pem_checkpoint(target);
    let mut pem = PemState(inside);
    let mut text = String::new();
    for step in 1..=budget {
        if row >= target { break; }
        row = vt.read_logical_text(row, &mut text);
        pem.observe(&text);
        if step % CHECKPOINT_INTERVAL == 0 || step == budget { record(row, pem.0); }
    }
    (row >= target).then_some(pem)
}

fn copy_state(vt: &aster_vt::Terminal, row: i32) -> PemState {
    scan_history(vt, row, SCAN_LIMIT, |_, _| {}).unwrap_or(PemState(true))
}

#[cfg(test)]
thread_local! { static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

impl PemState {
    pub fn observe(&mut self, line: &str) -> Option<Range<usize>> {
        #[cfg(test)]
        VISITS.with(|n| n.set(n.get() + 1));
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

pub(crate) fn copy(patterns: &Option<std::sync::Arc<Patterns>>, text: &str) -> String {
    patterns.as_ref().map_or_else(|| text.to_owned(), |mask| mask.redact(text))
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
            if index == PATTERNS.len() - 2 {
                spans.extend(rule.captures_iter(line).filter_map(|captures| captures.name("query").map(|m| m.range())));
            } else if index == PATTERNS.len() - 1 {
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

    pub fn mask_bytes(&self, bytes: &mut [u8]) {
        let mut pem = PemState::default();
        for line in bytes.split_mut(|b| *b == b'\n') {
            if let Ok(text) = std::str::from_utf8(line) {
                for span in self.stream_spans(text, &mut pem) { line[span].fill(b'*'); }
            } else {
                let mut text = String::new();
                let mut offsets = Vec::new();
                let mut at = 0;
                for chunk in line.utf8_chunks() {
                    text.push_str(chunk.valid());
                    offsets.extend(at..at + chunk.valid().len());
                    at += chunk.valid().len();
                    if !chunk.invalid().is_empty() {
                        text.push('\u{fffd}');
                        offsets.extend([at; 3]);
                        at += chunk.invalid().len();
                    }
                }
                offsets.push(at);
                for span in self.stream_spans(&text, &mut pem) { line[offsets[span.start]..offsets[span.end]].fill(b'*'); }
            }
        }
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
        let mut row = None;
        let mut pem = PemState::default();
        let mut line = None;
        let mut spans = Vec::new();
        let mut previous = None;
        vt.selected_cells_at(|entry| {
            let Some((point, _)) = entry else { previous = None; return };
            if row.is_none_or(|last| last < point.line.0) {
                let Some(next) = vt.logical_line_at(point.line.0) else { return };
                if row != Some(next.first - 1) { pem = copy_state(vt, next.first); }
                row = Some(next.last);
                spans = self.spans(&next.text, &mut pem);
                line = Some(next);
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

    pub(crate) fn mask_search_preview(&self, vt: &aster_vt::Terminal, hit: &mut aster_vt::buffer_text::BufferMatch, first: usize, last: usize) {
        use aster_vt::buffer_text::MatchPreview;
        let highlight = hit.preview.as_ref().is_some_and(|p| p.highlight.is_some());
        let mut preview = MatchPreview { text: String::new(), highlight: None };
        if let Some(line) = vt.logical_line_at(hit.line) {
            let spans = self.spans(&line.text, &mut copy_state(vt, line.first));
            let start = hit.first.saturating_sub(32).max(first);
            if start > first { preview.text.push('…'); }
            let end = (start + 128).min(last);
            for cell in line.cells.iter().filter(|c| c.row == hit.line && (start..end).contains(&c.columns.start)) {
                let before = preview.text.len();
                let i = spans.partition_point(|s| s.end <= cell.bytes.start);
                if cell.private || spans.get(i).is_some_and(|s| s.start < cell.bytes.end) {
                    preview.text.push('•');
                } else {
                    preview.text.push_str(&line.text[cell.bytes.clone()]);
                }
                if highlight && cell.columns.start >= hit.first && (hit.end_line > hit.line || cell.columns.start <= hit.last) {
                    preview.highlight.get_or_insert(before..before).end = preview.text.len();
                }
            }
        }
        hit.preview = Some(preview);
    }

    pub(crate) fn fragment(&self, vt: &aster_vt::Terminal, visible: usize, column: usize, text: &str) -> String {
        let row = vt.viewport_point(visible, column).line.0;
        if let Some(line) = vt.logical_line_at(row) {
            let mut pem = copy_state(vt, line.first);
            let Some(cell) = line.cells.iter().find(|c| c.row == row && c.columns.contains(&column)) else { return self.redact(text) };
            if cell.private { return "[redacted]".into(); }
            let start = cell.bytes.start;
            if !line.text[start..].starts_with(text) { return self.redact(text); }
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
    pub fn output_patterns(&self) -> Option<std::sync::Arc<Patterns>> { self.secret_patterns.clone() }

    pub(crate) fn toggle_secret_mask(&mut self) {
        use crate::config::MaskSecrets;
        let value = match (self.config.privacy.mask_secrets, self.last_mask_mode) {
            (MaskSecrets::Off, MaskSecrets::CopiesAndExports) => "copies-and-exports",
            (MaskSecrets::Off, _) => "screen-and-copies",
            _ => "off",
        };
        self.apply_setting("privacy.mask-secrets", value.into());
    }

    pub(crate) fn hovered_secret(&self, (x, y): (f32, f32), ctrl: bool) -> Option<(crate::panes::PaneId, &str)> {
        if !ctrl || self.config.privacy.mask_secrets != crate::config::MaskSecrets::ScreenAndCopies { return None; }
        let (pane, rect) = self.pane_at(x, y)?;
        let inner = crate::view::pane_inner_with(self.pane_terminal_rect(pane, rect), self.ui(), &self.config.terminal);
        if !inner.contains(x, y) { return None; }
        let (line, col, _) = self.cell_at(pane, rect, x, y);
        let hit = self.panes.get(&pane)?.screen_mask.row(line).iter().find(|hit| hit.columns.contains(&col))?;
        Some((pane, hit.value.as_ref()))
    }

    pub(crate) fn secret_at(&mut self, x: f32, y: f32) -> Option<String> {
        if self.config.privacy.mask_secrets == crate::config::MaskSecrets::Off { return None; }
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
    last_start: Option<(i64, PemState)>,
    pub(crate) pending: bool,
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

    pub(crate) fn prepare(&mut self, vt: &mut aster_vt::Terminal) -> (i32, PemState) {
        let (epoch, offset) = vt.history_coordinates();
        let top = -(vt.display_offset() as i32);
        let identity = (epoch, vt.mode().contains(aster_vt::TermMode::ALT_SCREEN), vt.size().cols, vt.size().rows);
        if self.identity != Some(identity) { self.last_start = None; self.lines.clear(); self.identity = Some(identity); }
        self.view = offset + i64::from(top);
        let first = vt.logical_start(top);
        let target = offset + i64::from(first);
        if let Some((_, state)) = self.last_start.filter(|(at, _)| *at == target) {
            self.pending = false;
            return (first, state);
        }
        let mut checkpoints = Vec::new();
        let budget = SCAN_LIMIT.saturating_sub(vt.size().rows).max(1);
        let state = scan_history(vt, first, budget, |row, inside| checkpoints.push((row, inside)));
        for (row, inside) in checkpoints { vt.record_pem_checkpoint(row, inside); }
        self.pending = state.is_none();
        self.last_start = state.map(|state| (target, state));
        (first, state.unwrap_or(PemState(true)))
    }

    pub(crate) fn update(&mut self, vt: &mut aster_vt::Terminal, patterns: &Patterns, generations: &[u64]) {
        let (mut row, mut pem) = self.prepare(vt);
        let (_, offset) = vt.history_coordinates();
        let top = -(vt.display_offset() as i32);
        let bottom = top + vt.size().rows as i32;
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
