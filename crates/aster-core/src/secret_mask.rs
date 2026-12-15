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

pub(crate) fn preview_state(vt: &aster_vt::Terminal, row: i32) -> Option<PemState> {
    scan_history(vt, row, SCAN_LIMIT, |_, _| {})
}

fn saved_prefix(vt: &aster_vt::Terminal, lines: &[String]) -> Option<PemState> {
    let (top, mut row) = vt.buffer_lines();
    let last = lines.last()?;
    if last.trim().is_empty() || last.starts_with('\x1b') && last.ends_with('\x07') { return None; }
    let mut text = String::new();
    for _ in 0..SCAN_LIMIT {
        if row < top { return None; }
        let start = vt.logical_start(row);
        vt.read_logical_text(start, &mut text);
        if !text.trim_end().is_empty() {
            let mut first = start;
            for _ in 1..lines.len() {
                if first <= top { return None; }
                first = vt.logical_start(first - 1);
            }
            return preview_state(vt, first);
        }
        row = start - 1;
    }
    None
}

fn copy_state(vt: &aster_vt::Terminal, row: i32) -> PemState {
    preview_state(vt, row).unwrap_or(PemState(true))
}

#[cfg(test)]
thread_local! { static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

impl PemState {
    pub(crate) fn unknown() -> Self { Self(true) }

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
        self.observed_spans(line, pem.observe(line))
    }

    pub(crate) fn observed_spans(&self, line: &str, pem: Option<Range<usize>>) -> Vec<Range<usize>> {
        let mut spans: Vec<_> = pem.into_iter().collect();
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
        self.stream_ranges(line, pem, false)
    }

    fn stream_ranges(&self, line: &str, pem: &mut PemState, adjacent: bool) -> Vec<Range<usize>> {
        static ESCAPES: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[@-_])").unwrap());
        let mut spans: Vec<Range<usize>> = Vec::new();
        let mut append = |range: Range<usize>| {
            if let Some(last) = spans.last_mut().filter(|last| range.start < last.end || adjacent && range.start == last.end) {
                last.end = last.end.max(range.end);
            } else { spans.push(range); }
        };
        if !line.as_bytes().contains(&27) {
            self.visit_ranges(line, pem.observe(line), |range| { append(range); Ok(()) }).unwrap();
            return spans;
        }
        let mut raw: Vec<Range<usize>> = Vec::new();
        let mut state = *pem;
        self.visit_ranges(line, state.observe(line), |range| {
            if let Some(last) = raw.last_mut().filter(|last| adjacent && last.end == range.start) {
                last.end = range.end;
            } else { raw.push(range); }
            Ok(())
        }).unwrap();
        let plain = ESCAPES.replace_all(line, "");
        let mut escapes = ESCAPES.find_iter(line).peekable();
        let mut skipped = 0;
        let mut raw = raw.into_iter().peekable();
        self.visit_ranges(&plain, pem.observe(&plain), |range| {
            while escapes.peek().is_some_and(|e| e.start() <= range.start + skipped) {
                skipped += escapes.next().unwrap().len();
            }
            let start = range.start + skipped;
            while escapes.peek().is_some_and(|e| e.start() < range.end + skipped) {
                skipped += escapes.next().unwrap().len();
            }
            while raw.peek().is_some_and(|r| r.start <= start) { append(raw.next().unwrap()); }
            append(start..range.end + skipped);
            Ok(())
        }).unwrap();
        raw.for_each(append);
        spans
    }

    pub(crate) fn saved_tail(&self, terminal: &crate::app::Shared, limit: usize) -> Vec<String> {
        let vt = terminal.lock();
        let lines = vt.saved_tail_with(limit, |text| std::borrow::Cow::Owned(self.redact(text)));
        let state = if lines.len() < limit || lines.is_empty() {
            PemState::default()
        } else {
            saved_prefix(&vt, &lines).unwrap_or_else(PemState::unknown)
        };
        drop(vt);
        self.mask_saved_from(lines, state)
    }

    pub(crate) fn mask_saved_lines(&self, lines: Vec<String>) -> Vec<String> {
        self.mask_saved_from(lines, PemState::default())
    }

    fn mask_saved_from(&self, mut lines: Vec<String>, mut pem: PemState) -> Vec<String> {
        if lines.iter().any(|line| line.contains('\n')) {
            let mut bytes = lines.join("\n").into_bytes();
            self.mask_stream(&mut bytes, &mut pem);
            return String::from_utf8_lossy(&bytes).split('\n').map(str::to_owned).collect();
        }
        for line in &mut lines {
            let mut bytes = std::mem::take(line).into_bytes();
            self.mask_stream(&mut bytes, &mut pem);
            *line = String::from_utf8(bytes).expect("masking preserves UTF-8 boundaries");
        }
        lines
    }

    pub fn mask_bytes(&self, bytes: &mut [u8]) {
        self.mask_stream(bytes, &mut PemState::default());
    }

    fn mask_stream(&self, bytes: &mut [u8], pem: &mut PemState) {
        for line in bytes.split_mut(|b| *b == b'\n') {
            let text = String::from_utf8_lossy(line);
            let mut ranges = self.stream_ranges(&text, pem, true);
            if matches!(text, std::borrow::Cow::Owned(_)) && !ranges.is_empty() {
                let mut chunks = line.utf8_chunks().peekable();
                let (mut original, mut converted) = (0, 0);
                let mut boundary = |at: usize| {
                    while let Some(chunk) = chunks.peek() {
                        let valid = chunk.valid().len();
                        if at <= converted + valid { break; }
                        original += valid + chunk.invalid().len();
                        converted += valid + 3;
                        chunks.next();
                    }
                    original + (at - converted)
                };
                for span in &mut ranges {
                    span.start = boundary(span.start);
                    span.end = boundary(span.end);
                }
            }
            for span in ranges { line[span].fill(b'*'); }
        }
    }

    pub fn redact_line(&self, line: &str, pem: &mut PemState) -> String {
        let mut result = String::new();
        self.append_redacted(line, pem, &mut result);
        result
    }

    fn append_redacted(&self, line: &str, pem: &mut PemState, result: &mut String) {
        let mut last = 0;
        for range in self.spans(line, pem) {
            result.push_str(&line[last..range.start]);
            result.push_str("[redacted]");
            last = range.end;
        }
        result.push_str(&line[last..]);
    }

    pub fn redact(&self, text: &str) -> String {
        self.redact_from(text, PemState::default())
    }

    fn redact_from(&self, text: &str, mut pem: PemState) -> String {
        let mut result = String::with_capacity(text.len());
        for (index, line) in text.split('\n').enumerate() {
            if index != 0 { result.push('\n'); }
            self.append_redacted(line, &mut pem, &mut result);
        }
        result
    }

    pub(crate) fn terminal_tail(&self, terminal: &crate::app::Shared, count: usize) -> String {
        if count == 0 { return String::new(); }
        let mut vt = terminal.lock();
        let (top, mut end) = vt.buffer_lines();
        if count >= (end - top + 1) as usize {
            let text = vt.protected_buffer_text();
            drop(vt);
            return self.redact_tail(&text, count, PemState::default());
        }
        let mut lines = Vec::new();
        let mut needed = count;
        while end >= top && needed != 0 {
            let start = vt.logical_start(end);
            let mut line = String::new();
            vt.read_logical_text(start, &mut line);
            if needed < count || !line.trim_end().is_empty() { needed -= 1; }
            lines.push(line);
            end = start - 1;
        }
        let first = end + 1;
        let mut checkpoints = Vec::new();
        let pem = scan_history(&vt, first, usize::MAX, |row, inside| checkpoints.push((row, inside))).unwrap_or_else(PemState::unknown);
        for (row, inside) in checkpoints { vt.record_pem_checkpoint(row, inside); }
        drop(vt);
        lines.reverse();
        self.redact_tail(&lines.join("\n"), count, pem)
    }

    pub(crate) fn redact_tail(&self, text: &str, count: usize, mut pem: PemState) -> String {
        if count == 0 { return String::new(); }
        let start = text.trim_end().rmatch_indices('\n').nth(count - 1).map_or(0, |(at, _)| at + 1);
        for line in text[..start].split_terminator('\n') { pem.observe(line); }
        let masked = self.redact_from(&text[start..], pem);
        let suffix = masked.trim_end();
        let mut lines: Vec<_> = suffix.lines().rev().take(count).collect();
        lines.reverse();
        lines.join("\n")
    }

    fn archive_ranges<'a>(&'a self, line: &'a str, index: usize) -> Box<dyn Iterator<Item = Range<usize>> + 'a> {
        let rule = &self.rules[index];
        if index == PATTERNS.len() - 2 {
            Box::new(rule.captures_iter(line).filter_map(|c| c.name("query").map(|m| m.range())))
        } else if index == PATTERNS.len() - 1 {
            Box::new(rule.captures_iter(line).filter_map(|c| {
                ["double", "single", "bare"].iter().find_map(|name| c.name(name)).filter(|m| !m.is_empty()).map(|m| m.range())
            }))
        } else {
            Box::new(rule.find_iter(line).filter(|m| !m.is_empty()).map(|m| m.range()))
        }
    }

    pub(crate) fn visit_ranges(&self, line: &str, pem: Option<Range<usize>>, mut emit: impl FnMut(Range<usize>) -> std::io::Result<()>) -> std::io::Result<()> {
        use std::cmp::Reverse;
        let mut pending: Option<Range<usize>> = None;
        let mut streams = Vec::new();
        let mut queue = std::collections::BinaryHeap::new();
        if let Some(range) = pem {
            queue.push(Reverse((range.start, range.end, usize::MAX)));
        }
        for index in self.set.matches(line) {
            let mut stream = self.archive_ranges(line, index);
            if let Some(range) = stream.next() {
                queue.push(Reverse((range.start, range.end, streams.len())));
                streams.push(stream);
            }
        }
        if queue.len() == 1 {
            let Reverse((start, end, i)) = queue.pop().unwrap();
            emit(start..end)?;
            if let Some(stream) = streams.get_mut(i) {
                for range in stream { emit(range)?; }
            }
            return Ok(());
        }
        while let Some(mut head) = queue.peek_mut() {
            let Reverse((start, end, i)) = *head;
            if let Some(next) = streams.get_mut(i).and_then(Iterator::next) {
                *head = Reverse((next.start, next.end, i));
            } else {
                std::collections::binary_heap::PeekMut::pop(head);
            }
            if let Some(range) = pending.as_mut().filter(|range| start < range.end) {
                range.end = range.end.max(end);
            } else if let Some(range) = pending.replace(start..end) {
                emit(range)?;
            }
        }
        if let Some(range) = pending { emit(range)?; }
        Ok(())
    }

    pub(crate) fn window_spans(&self, line: &str, pem: Option<Range<usize>>, cells: &[aster_vt::buffer_text::LogicalCell]) -> Vec<Range<usize>> {
        let mut spans = Vec::new();
        let mut remaining = cells;
        self.visit_ranges(line, pem, |hit| {
            while let Some((cell, rest)) = remaining.split_first() {
                if cell.bytes.end > hit.start {
                    if cell.bytes.start < hit.end { spans.push(hit); }
                    break;
                }
                remaining = rest;
            }
            Ok(())
        }).unwrap();
        spans
    }

    fn write_line(&self, line: &str, pem: &mut PemState, output: &mut impl std::io::Write) -> std::io::Result<()> {
        let mut last = 0;
        self.visit_ranges(line, pem.observe(line), |range| {
            if last < range.start { output.write_all(&line.as_bytes()[last..range.start])?; }
            output.write_all(b"[redacted]")?;
            last = range.end;
            Ok(())
        })?;
        output.write_all(&line.as_bytes()[last..])
    }

    pub fn write_redacted(&self, mut source: impl std::io::BufRead, output: impl std::io::Write) -> std::io::Result<()> {
        use std::io::Write;
        let mut output = std::io::BufWriter::with_capacity(8192, output);
        let mut bytes = Vec::new();
        let mut pem = PemState::default();
        while let Some(newline) = crate::archive_lines::read(&mut source, &mut bytes, crate::archive_lines::LIMIT)? {
            let line = std::str::from_utf8(&bytes).map_err(std::io::Error::other)?;
            let body = line.trim_end_matches('\r');
            self.write_line(body, &mut pem, &mut output)?;
            output.write_all(&bytes[body.len()..])?;
            if newline { output.write_all(b"\n")?; }
        }
        output.flush()
    }

    pub(crate) fn selection(&self, vt: &aster_vt::Terminal) -> SelectionMask {
        let version = vt.buffer_version();
        let mut masked = SelectionMask::default();
        let mut text = String::new();
        let mut pem = PemState::default();
        let mut logical = None;
        let mut page = None;
        let mut page_start = 0;
        let mut byte_offset = 0;
        let mut cell_index = 0;
        let mut spans = Vec::new();
        let mut span = 0;
        let mut previous = None;
        let mut index = 0;
        vt.selected_cells_at(|entry| {
            let Some((point, _)) = entry else { previous = None; return };
            let row = point.line.0;
            let col = point.column.0;
            if logical.is_none_or(|end| row >= end) {
                let first = vt.logical_start(row);
                if logical != Some(first) { pem = copy_state(vt, first); }
                logical = Some(vt.read_logical_text(first, &mut text));
                spans = self.spans(&text, &mut pem);
                span = 0;
                previous = None;
                page = None;
                page_start = first;
                byte_offset = 0;
            }
            while page.as_ref().is_none_or(|p: &aster_vt::buffer_text::LogicalLine| p.last < row) {
                if let Some(old) = page.take() {
                    page_start = old.last + 1;
                    byte_offset += old.text.len();
                }
                let fragment = vt.buffer_fragment(version, page_start, 128, (row,col)..(i32::MAX,0)).expect("selection inside locked buffer");
                page = Some(fragment.line);
                cell_index = 0;
            }
            let cells = &page.as_ref().unwrap().cells;
            while cells.get(cell_index).is_some_and(|c| (c.row,c.columns.start) < (row,col)) { cell_index += 1; }
            let hit = match cells.get(cell_index).filter(|c| (c.row,c.columns.start) == (row,col)) {
                Some(cell) if !cell.private => {
                    while spans.get(span).is_some_and(|r| r.end <= byte_offset + cell.bytes.start) { span += 1; }
                    spans.get(span).filter(|r| r.start < byte_offset + cell.bytes.end).map(|r| r.start)
                }
                _ => Some(usize::MAX),
            };
            if let Some(id) = hit {
                if previous == Some(id) { masked.0.last_mut().unwrap().end += 1; }
                else { masked.0.push(index..index + 1); }
            }
            previous = hit;
            index += 1;
        });
        masked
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
pub(crate) struct SelectionMask(Vec<Range<usize>>);

impl SelectionMask {
    pub(crate) fn replacements(&self) -> impl FnMut() -> Option<&'static str> + '_ {
        let mut ranges = self.0.iter().peekable();
        let mut index = 0;
        move || {
            let at = index;
            index += 1;
            if ranges.peek().is_some_and(|range| range.end <= at) { ranges.next(); }
            ranges.peek().filter(|range| range.start <= at).map(|range| if range.start == at { "[redacted]" } else { "" })
        }
    }

    pub(crate) fn text(&self, vt: &aster_vt::Terminal) -> Option<String> {
        if self.0.is_empty() { return vt.selection_text(); }
        let mut text = String::new();
        let mut replacement = self.replacements();
        vt.selected_cells_at(|entry| match entry {
            None => text.push('\n'),
            Some((_, cell)) => match replacement() {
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
        Some((pane, &hit.value))
    }

    pub(crate) fn secret_at(&mut self, x: f32, y: f32) -> Option<Secret> {
        if self.config.privacy.mask_secrets == crate::config::MaskSecrets::Off { return None; }
        let (pane, rect) = self.pane_at(x, y)?;
        let inner = crate::view::pane_inner_with(self.pane_terminal_rect(pane, rect), self.ui(), &self.config.terminal);
        if !inner.contains(x, y) || self.file_viewers.contains_key(&pane) || self.git_views.contains_key(&pane) { return None; }
        let (line, col, _) = self.cell_at(pane, rect, x, y);
        let state = self.panes.get_mut(&pane)?;
        let terminal = self.rewind.as_ref().filter(|v| v.pane == pane).map_or(&state.terminal, |v| &v.screen);
        let mut vt = terminal.lock();
        state.screen_mask.refresh(&mut vt, self.secret_patterns.as_ref()?);
        state.screen_mask.row(line).iter().find(|hit| hit.columns.contains(&col)).map(|hit| hit.value.clone())
    }

    pub(crate) fn selection_mask(&self, terminal: &aster_vt::Terminal) -> SelectionMask {
        self.secret_patterns.as_ref().map_or_else(Default::default, |patterns| patterns.selection(terminal))
    }

    pub(crate) fn redact_output(&self, text: String) -> String {
        match &self.secret_patterns { Some(patterns) => patterns.redact(&text), None => text }
    }
}

#[derive(Clone)]
pub(crate) struct Secret {
    text: std::sync::Arc<String>,
    bytes: Range<usize>,
}

impl std::ops::Deref for Secret {
    type Target = str;

    fn deref(&self) -> &str { &self.text[self.bytes.clone()] }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("[redacted]") }
}

impl PartialEq for Secret {
    fn eq(&self, other: &Self) -> bool {
        (std::sync::Arc::ptr_eq(&self.text, &other.text) && self.bytes == other.bytes) || **self == **other
    }
}

#[derive(Clone)]
pub(crate) struct CellSecret {
    pub columns: Range<usize>,
    pub value: Secret,
}

pub(crate) fn mapped_cells(
    vt: &aster_vt::Terminal, text: &str, start: i32, end: i32, mut offset: usize,
    mut include: impl FnMut(i32, usize) -> bool, cells: &mut Vec<aster_vt::buffer_text::LogicalCell>,
) -> bool {
    use aster_vt::Flags;
    use aster_vt::buffer_text::LogicalCell;
    let mut valid = true;
    vt.buffer_cells(start, end, |v| {
        let flags = v.cell.flags;
        if !Flags::all().contains(flags) { valid = false; return; }
        if !valid || offset >= text.len() { return; }
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) { return; }
        let begin = offset;
        for c in std::iter::once(v.cell.c).chain(v.cell.zerowidth().unwrap_or_default().iter().copied()) {
            if !text[offset..].starts_with(c) { valid = false; return; }
            offset += c.len_utf8();
        }
        if !include(start + v.line as i32, v.col) { return; }
        let width = if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
        cells.push(LogicalCell { private: false, bytes: begin..offset, row: start + v.line as i32, columns: v.col..v.col + width });
    });
    valid
}

fn screen_line(vt: &aster_vt::Terminal, first: i32, top: i32, bottom: i32) -> Option<aster_vt::buffer_text::LogicalLine> {
    use aster_vt::buffer_text::LogicalLine;
    if first >= top && bottom > vt.buffer_lines().1 { return vt.logical_line_at(first); }
    let mut text = String::new();
    let last = vt.read_logical_text(first, &mut text) - 1;
    if last < first { return None; }
    let start = first.max(top);
    let offset = if first < start {
        let mut suffix = String::new();
        vt.read_logical_text(start, &mut suffix);
        if !text.ends_with(&suffix) { return vt.logical_line_at(first); }
        text.len() - suffix.len()
    } else { 0 };
    let mut cells = Vec::new();
    if !mapped_cells(vt, &text, start, last.min(bottom - 1), offset, |_, _| true, &mut cells) { return vt.logical_line_at(first); }
    Some(LogicalLine { first, last, text, cells })
}

struct ScreenLine {
    visible_start: usize,
    before: PemState,
    after: PemState,
    generations: Vec<u64>,
    text: std::sync::Arc<String>,
    spans: Vec<Range<usize>>,
    height: usize,
    cells: Vec<Vec<CellSecret>>,
}

#[derive(Default)]
pub(crate) struct Screen {
    lines: std::collections::BTreeMap<i64, ScreenLine>,
    last_start: Option<(i64, PemState)>,
    prepared: Option<(u64, i32, i64, i32)>,
    pub(crate) pending: bool,
    view: i64,
    identity: Option<(u64, bool, usize, usize)>,
    output: u64,
    pub(crate) generations: Vec<u64>,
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
        let seq = vt.output_seq();
        let first = match self.prepared {
            Some((version, viewport, shift, first)) if self.last_start.is_some() && (version, viewport, shift) == (seq, top, offset) => first,
            _ => {
                let first = vt.logical_start(top);
                self.prepared = Some((seq, top, offset, first));
                first
            }
        };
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

    pub(crate) fn has_cache(&self) -> bool {
        self.identity.is_some() || self.sticky.is_some()
    }

    pub(crate) fn refresh(&mut self, vt: &mut aster_vt::Terminal, patterns: &Patterns) -> &[u64] {
        let (epoch, offset) = vt.history_coordinates();
        let size = vt.size();
        let identity = (epoch, vt.mode().contains(aster_vt::TermMode::ALT_SCREEN), size.cols, size.rows);
        let same = self.identity == Some(identity) && !self.pending && self.output == vt.output_seq()
            && self.view == offset - vt.display_offset() as i64;
        let current = vt.row_generations();
        if !same || current != self.generations {
            let mut generations = std::mem::take(&mut self.generations);
            generations.clear();
            generations.extend_from_slice(current);
            self.update(vt, patterns, &generations);
            self.generations = generations;
        }
        &self.generations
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
                entry.visible_start == (row.max(top) - row) as usize && entry.before == pem && entry.generations == slice && ((row >= top && end < bottom) || self.output == vt.output_seq())
            });
            if !valid {
                let Some(line) = screen_line(vt, row, top, bottom) else { break };
                let height = (line.last - line.first + 1) as usize;
                let gens = generations[(row.max(top)-top) as usize..(line.last.min(bottom-1)-top+1) as usize].to_vec();
                let before = pem;
                let visible_start = (row.max(top) - row) as usize;
                let spans = if let Some(entry) = cached.take().filter(|e| e.before == pem && *e.text == line.text &&
                    e.visible_start == visible_start && e.generations == gens && e.height == height) {
                    pem = entry.after;
                    entry.spans
                } else {
                    let start = line.cells.partition_point(|c| c.row < top);
                    let end = line.cells.partition_point(|c| c.row < bottom);
                    patterns.window_spans(&line.text, pem.observe(&line.text), &line.cells[start..end])
                };
                let mut cells = vec![Vec::<CellSecret>::new(); gens.len()];
                let text = std::sync::Arc::new(line.text);
                for range in &spans {
                    let start = line.cells.partition_point(|cell| cell.bytes.end <= range.start);
                    if line.cells.get(start).is_none_or(|cell| cell.bytes.start >= range.end) { continue; }
                    for cell in line.cells[start..].iter().take_while(|cell| cell.bytes.start < range.end) {
                        if !(top..bottom).contains(&cell.row) { continue; }
                        let hits = &mut cells[(cell.row-row.max(top)) as usize];
                        if let Some(hit) = hits.last_mut().filter(|h| h.value.bytes == *range && h.columns.end == cell.columns.start) {
                            hit.columns.end = cell.columns.end;
                        } else { hits.push(CellSecret { columns: cell.columns.clone(), value: Secret { text: text.clone(), bytes: range.clone() } }); }
                    }
                }
                cached = Some(ScreenLine { visible_start, before, after: pem, text, height, generations: gens, cells, spans });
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
        self.lines.range(..=row).next_back().and_then(|(&start, entry)| entry.cells.get(((row-start) as usize).checked_sub(entry.visible_start)?)).map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
#[path = "../test/secret_mask.rs"]
mod tests;
