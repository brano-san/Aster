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

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Key { #[default] Outside, Assumed, Inside }

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PemState(Key);

pub(crate) const SCAN_LIMIT: usize = 2000;
const SCAN_CELLS: usize = 1024 * 1024;
const CHECKPOINT_INTERVAL: usize = 128;
const OPENING_LINES: usize = 256;
const OPENING_BYTES: usize = 32 * 1024;
const KEY_WIDTH: usize = 24;
const LABEL_END: &str = "PRIVATE KEY-----";

static ESCAPES: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[@-_])").unwrap());

static CUT_ESCAPE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"^(?:\[[0-?]*|[0-9:;]*[:;][0-9:;]*)[ -/]*[@-~]").unwrap());

fn cut_escape(text: &str) -> usize { CUT_ESCAPE.find(text).map_or(0, |tail| tail.len()) }

fn without_escapes(line: &str) -> std::borrow::Cow<'_, str> {
    if line.as_bytes().contains(&27) { ESCAPES.replace_all(line, "") } else { std::borrow::Cow::Borrowed(line) }
}

fn key_text(line: &str) -> bool {
    !line.is_empty() && line.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'+' | b'='))
}

fn key_heading(line: &str) -> bool {
    LABEL_END.ends_with(line) || line.ends_with(LABEL_END) || line.starts_with("Proc-Type: ") || line.starts_with("DEK-Info: ")
}

fn key_boundary(line: &str, marker: &str) -> bool {
    line.strip_prefix(marker).and_then(|s| s.strip_suffix(LABEL_END))
        .is_some_and(|kind| kind.bytes().all(|b| b.is_ascii_uppercase() || b == b' '))
}

fn scan_rows(vt: &aster_vt::Terminal) -> usize { (SCAN_CELLS / vt.size().cols).max(1) }

fn read_line(vt: &aster_vt::Terminal, row: i32, rows: usize, text: &mut String) -> Option<i32> {
    let next = vt.read_bounded_text(row, rows, text);
    #[cfg(test)]
    CELLS.with(|n| n.set(n.get() + next.map_or(rows, |next| (next - row) as usize) * vt.size().cols));
    next
}

fn scan_history(vt: &aster_vt::Terminal, target: i32, budget: usize, mut record: impl FnMut(i32, bool)) -> Option<PemState> {
    let (mut row, mut pem) = PemState::before(vt, target);
    let mut text = String::new();
    let mut rows = if budget == usize::MAX { usize::MAX } else { scan_rows(vt) };
    for step in 1..=budget {
        if row >= target { break; }
        let first = row;
        row = read_line(vt, row, rows, &mut text)?;
        rows -= (row - first) as usize;
        pem.observe(&text);
        if step % CHECKPOINT_INTERVAL == 0 || step == budget {
            if let Some(inside) = pem.known() { record(row, inside); }
        }
    }
    (row >= target).then_some(pem)
}

pub(crate) fn preview_state(vt: &aster_vt::Terminal, row: i32) -> Option<PemState> {
    scan_history(vt, row, SCAN_LIMIT, |_, _| {})
}

fn saved_with_prefix(terminal: &crate::app::Shared, limit: usize, clean: impl Fn(&str) -> std::borrow::Cow<'_, str>) -> (Vec<String>, PemState) {
    let (snapshot, version, initial) = {
        let mut vt = terminal.lock();
        let evicted = !vt.mode().contains(aster_vt::TermMode::ALT_SCREEN) && vt.history_coordinates().1 > -i64::from(vt.buffer_lines().0);
        let initial = if evicted { PemState::unknown() } else { PemState::before(&vt, vt.buffer_lines().0).1 };
        (vt.saved_tail_snapshot(limit), vt.buffer_version(), initial)
    };
    let lines = snapshot.serialize(clean);
    let state = if lines.len() < limit || lines.is_empty() { initial } else {
        let vt = terminal.lock();
        if vt.buffer_version() == version { saved_prefix(&vt, &lines, initial) } else { PemState::unknown() }
    };
    (lines, state)
}

fn saved_prefix(vt: &aster_vt::Terminal, lines: &[String], initial: PemState) -> PemState {
    let (top, mut row) = vt.buffer_lines();
    let Some(last) = lines.iter().rposition(|line| line.split('\x07').any(|piece| {
        !piece.split('\x1b').next().unwrap_or_default().trim().is_empty()
    })) else { return initial };
    let mut text = String::new();
    while row >= top {
        let start = vt.logical_start(row);
        vt.read_logical_text(start, &mut text);
        if !text.trim_end().is_empty() {
            let mut first = start;
            for _ in 0..last {
                if first <= top { return initial; }
                first = vt.logical_start(first - 1);
            }
            if first == top { return initial; }
            let (mut current, mut pem) = if initial == PemState::unknown() { (top, initial) } else { PemState::before(vt, first) };
            while current < first {
                current = vt.read_logical_text(current, &mut text);
                pem.observe(&text);
            }
            return pem;
        }
        row = start - 1;
    }
    initial
}

fn copy_state(vt: &aster_vt::Terminal, row: i32) -> PemState {
    preview_state(vt, row).unwrap_or(PemState::unknown())
}

#[cfg(test)]
thread_local! {
    static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CELLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl PemState {
    pub(crate) fn unknown() -> Self { Self(Key::Inside) }

    fn known(self) -> Option<bool> { (self.0 != Key::Assumed).then_some(self.0 == Key::Inside) }

    pub fn after(lines: &[impl AsRef<str>]) -> Self {
        let Some((first, rest)) = lines.split_first() else { return Self::default() };
        let first = &first.as_ref()[cut_escape(first.as_ref())..];
        let lines = || std::iter::once(first).chain(rest.iter().map(AsRef::as_ref));
        let mut pem = Self::opening(lines());
        for line in lines() { pem.observe(&without_escapes(line)); }
        pem
    }

    pub(crate) fn near(vt: &aster_vt::Terminal, row: i32) -> Self {
        preview_state(vt, row).unwrap_or_else(|| {
            let limit = scan_rows(vt);
            let mut start = vt.buffer_chunk_start(row - SCAN_LIMIT.min(limit) as i32, 1, limit as i32);
            let mut pem = Self::opening_at(vt, start);
            let mut text = String::new();
            while start < row {
                let Some(next) = read_line(vt, start, limit, &mut text) else { return Self::unknown() };
                start = next;
                pem.observe(&text);
            }
            pem
        })
    }

    pub(crate) fn at_cursor(vt: &aster_vt::Terminal) -> (Self, String) {
        let (first, begun) = vt.line_to_cursor((OPENING_BYTES / vt.size().cols) as i32);
        let mut pem = Self::near(vt, first);
        if !vt.mode().contains(aster_vt::TermMode::ALT_SCREEN) { return (pem, begun); }
        pem.observe(&begun);
        (pem, String::new())
    }

    fn opening(lines: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        let mut remaining = OPENING_BYTES;
        let mut previous = [0; 3];
        let mut shaped = false;
        for (index, line) in lines.into_iter().enumerate() {
            let line = line.as_ref();
            if index == OPENING_LINES || line.len() >= remaining { return Self::default(); }
            remaining -= line.len() + 1;
            let line = without_escapes(line);
            let line = line.trim();
            if key_boundary(line, "-----END ") { return Self(Key::Assumed); }
            if line.starts_with("-----END ") && line.ends_with("-----") && !line.contains("PRIVATE KEY") { return Self::default(); }
            if key_text(line) {
                let mixed = line.bytes().any(|b| b.is_ascii_uppercase()) && line.bytes().any(|b| b.is_ascii_lowercase()) && line.bytes().any(|b| b.is_ascii_digit());
                let length = if mixed { line.len() } else { 0 };
                let [last, second, third] = previous;
                shaped |= length >= KEY_WIDTH && (length == last || length == second && last != 0 && last == third);
                previous = [length, last, second];
            } else if !key_heading(line) || key_boundary(line, "-----BEGIN ") { break; }
        }
        Self(if shaped { Key::Assumed } else { Key::Outside })
    }

    pub(crate) fn before(vt: &aster_vt::Terminal, row: i32) -> (i32, Self) {
        let (start, inside) = vt.pem_checkpoint(row);
        if let Some(inside) = inside { return (start, Self(if inside { Key::Inside } else { Key::Outside })); }
        (start, Self::opening_at(vt, start))
    }

    fn opening_at(vt: &aster_vt::Terminal, mut next: i32) -> Self {
        let version = vt.buffer_version();
        let rows = (OPENING_BYTES / vt.size().cols).max(1);
        Self::opening(std::iter::from_fn(|| {
            let fragment = vt.buffer_fragment(version, next, rows, (next, 0)..(next, 0))?;
            next = fragment.line.last + 1;
            Some(fragment.line.text)
        }))
    }

    pub fn follow(&mut self, line: &[u8]) {
        if self.0 == Key::Assumed || line.contains(&b'-') { self.observe(&without_escapes(&String::from_utf8_lossy(line))); }
    }

    pub fn observe(&mut self, line: &str) -> Option<Range<usize>> {
        #[cfg(test)]
        VISITS.with(|n| n.set(n.get() + 1));
        let trimmed = line.trim();
        if key_boundary(trimmed, "-----BEGIN ") {
            self.0 = Key::Inside;
        } else if self.0 != Key::Outside && key_boundary(trimmed, "-----END ") {
            self.0 = Key::Outside;
        } else if self.0 == Key::Outside || !key_text(trimmed) {
            if self.0 == Key::Assumed && !key_heading(trimmed) { self.0 = Key::Outside; }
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
        self.ranges(line, pem).collect()
    }

    pub fn stream_spans(&self, line: &str, pem: &mut PemState) -> Vec<Range<usize>> {
        let mut spans = Vec::new();
        self.visit_stream_spans(line, pem, |range| spans.push(range));
        spans
    }

    pub fn visit_stream_spans(&self, line: &str, pem: &mut PemState, mut visit: impl FnMut(Range<usize>)) {
        let mut pending: Option<Range<usize>> = None;
        self.stream_ranges(line, pem, |range| {
            if let Some(last) = pending.as_mut().filter(|last| range.start < last.end) {
                last.end = last.end.max(range.end);
            } else if let Some(last) = pending.replace(range) { visit(last); }
        });
        if let Some(last) = pending { visit(last); }
    }

    fn stream_ranges(&self, line: &str, pem: &mut PemState, mut append: impl FnMut(Range<usize>)) {
        if !line.as_bytes().contains(&27) {
            self.ranges(line, pem.observe(line)).for_each(append);
            return;
        }
        let mut state = *pem;
        let mut raw = self.ranges(line, state.observe(line)).peekable();
        let plain = without_escapes(line);
        let mut escapes = ESCAPES.find_iter(line).peekable();
        let mut skipped = 0;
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
    }

    pub(crate) fn saved_tail(&self, terminal: &crate::app::Shared, limit: usize) -> Vec<String> {
        let (lines, state) = saved_with_prefix(terminal, limit, |text| {
            if !text.contains('\n') && !self.set.is_match(text) { std::borrow::Cow::Borrowed(text) }
            else { std::borrow::Cow::Owned(self.redact(text)) }
        });
        self.mask_saved_from(lines, state)
    }

    pub(crate) fn mask_saved_lines(&self, lines: Vec<String>) -> Vec<String> {
        let state = PemState::opening(lines.iter().flat_map(|line| line.split('\n')));
        self.mask_saved_from(lines, state)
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
        let text = String::from_utf8_lossy(bytes);
        let cut = cut_escape(&text);
        let mut pem = PemState::opening(text[cut..].split('\n'));
        let line = if cut == 0 { 0 } else { bytes.iter().position(|b| *b == b'\n').unwrap_or(bytes.len()) };
        let mut first = bytes[..line].to_vec();
        self.mask_stream(&mut first, &mut PemState::default());
        self.mask_stream(&mut bytes[cut..], &mut pem);
        for (byte, masked) in bytes.iter_mut().zip(first) { if masked == b'*' { *byte = b'*'; } }
    }

    fn write_ranges(&self, text: &str, pem: &mut PemState) -> Vec<Range<usize>> {
        let mut ranges: Vec<Range<usize>> = Vec::new();
        self.stream_ranges(text, pem, |range| {
            if let Some(last) = ranges.last_mut().filter(|last| range.start <= last.end) {
                last.end = last.end.max(range.end);
            } else { ranges.push(range); }
        });
        ranges
    }

    fn mask_stream(&self, bytes: &mut [u8], pem: &mut PemState) {
        for line in bytes.split_mut(|b| *b == b'\n') {
            let text = String::from_utf8_lossy(line);
            let mut ranges = self.write_ranges(&text, pem);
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
        for range in self.ranges(line, pem.observe(line)) {
            result.push_str(&line[last..range.start]);
            result.push_str("[redacted]");
            last = range.end;
        }
        result.push_str(&line[last..]);
    }

    pub fn redact(&self, text: &str) -> String {
        self.redact_from(text, PemState::default())
    }

    pub(crate) fn redact_buffer(&self, text: &str) -> String {
        self.redact_from(text, PemState::opening(text.split('\n')))
    }

    pub(crate) fn terminal_dump(&self, terminal: &crate::app::Shared) -> String {
        let mut vt = terminal.lock();
        let [history, screen] = vt.dump_rows().map(|rows| self.masked_rows(&mut vt, rows));
        vt.dump(&history, &screen)
    }

    fn masked_rows(&self, vt: &mut aster_vt::Terminal, rows: Range<i32>) -> Vec<String> {
        let mut hidden = vec![Vec::<Range<usize>>::new(); rows.len()];
        let limit = scan_rows(vt) as i32;
        let first = vt.buffer_chunk_start(rows.start, 1, limit);
        let mut pem = PemState::near(vt, first);
        let mut capture = Capture { first: Some(first), next: first, pem, ..Capture::default() };
        let whole = first == vt.buffer_lines().0 || rows.start - first < limit;
        if whole && (0..=SCAN_CELLS / SCREEN_CELLS).any(|_| capture.collect(vt, rows.clone(), true)) {
            for line in capture.visible {
                for span in self.window_spans(&line.text, pem.observe(&line.text), &line.cells) {
                    let start = line.cells.partition_point(|cell| cell.bytes.end <= span.start);
                    let mut previous = None;
                    for cell in line.cells[start..].iter().take_while(|cell| cell.bytes.start < span.end) {
                        let row = &mut hidden[(cell.row - rows.start) as usize];
                        if previous.replace(cell.row) == Some(cell.row) { row.last_mut().unwrap().end = cell.columns.end; }
                        else { row.push(cell.columns.clone()); }
                    }
                }
            }
        } else { hidden.fill(std::iter::once(0..vt.size().cols).collect()); }
        rows.zip(hidden).map(|(row, hidden)| vt.dump_row(row, &hidden)).collect()
    }

    fn redact_from(&self, text: &str, mut pem: PemState) -> String {
        let mut result = String::with_capacity(text.len());
        for (index, line) in text.split('\n').enumerate() {
            if index != 0 { result.push('\n'); }
            self.append_redacted(line, &mut pem, &mut result);
        }
        result
    }

    pub(crate) fn buffer_text(terminal: &crate::app::Shared) -> String {
        if let Some(snapshot) = aster_vt::Terminal::buffer_snapshot(terminal, || false) {
            return snapshot.pages.concat();
        }
        let vt = terminal.lock();
        let (mut row, bottom) = vt.buffer_lines();
        let mut text = String::new();
        let mut line = String::new();
        while row <= bottom {
            row = vt.read_logical_text(row, &mut line);
            text.push_str(&line);
            if row <= bottom { text.push('\n'); }
        }
        text
    }

    pub(crate) fn terminal_tail(&self, terminal: &crate::app::Shared, count: usize) -> String {
        if count == 0 { return String::new(); }
        let mut vt = terminal.lock();
        let (top, mut end) = vt.buffer_lines();
        if count >= (end - top + 1) as usize {
            drop(vt);
            let text = Self::buffer_text(terminal);
            return self.redact_tail(&text, count, PemState::opening(text.split('\n')));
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

    fn ranges<'a>(&'a self, line: &'a str, pem: Option<Range<usize>>) -> impl Iterator<Item = Range<usize>> + 'a {
        use std::cmp::Reverse;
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
        let mut pending: Option<Range<usize>> = None;
        std::iter::from_fn(move || {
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
                    return Some(range);
                }
            }
            pending.take()
        })
    }

    pub(crate) fn visit_ranges(&self, line: &str, pem: Option<Range<usize>>, emit: impl FnMut(Range<usize>) -> std::io::Result<()>) -> std::io::Result<()> {
        self.ranges(line, pem).try_for_each(emit)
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
        use std::io::{Read, Write};
        let mut output = std::io::BufWriter::with_capacity(8192, output);
        let mut head = Vec::new();
        source.by_ref().take(OPENING_BYTES as u64).read_to_end(&mut head)?;
        let mut pem = PemState::opening(String::from_utf8_lossy(&head).split('\n'));
        let mut source = head.chain(source);
        let mut bytes = Vec::new();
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
        struct Row {
            row: i32,
            columns: Range<usize>,
            separate: bool,
        }

        let mut rows: Vec<Row> = Vec::new();
        let mut separate = true;
        vt.selected_cells_at(|entry| {
            let Some((point, _)) = entry else { separate = true; return };
            let row = point.line.0;
            let col = point.column.0;
            if let Some(last) = rows.last_mut().filter(|last| !separate && last.row == row) {
                last.columns.end = col + 1;
            } else {
                rows.push(Row { row, columns: col..col + 1, separate });
                separate = false;
            }
        });
        let version = vt.buffer_version();
        let mut masked = SelectionMask::default();
        let mut text = String::new();
        let mut pem = PemState::default();
        let mut next = None;
        let mut index = 0;
        let mut rows = rows.as_slice();
        while let Some(head) = rows.first() {
            let first = vt.logical_start(head.row);
            if next != Some(first) { pem = copy_state(vt, first); }
            let end = vt.read_logical_text(first, &mut text);
            next = Some(end);
            let mut ranges = self.ranges(&text, pem.observe(&text)).peekable();
            let mut previous = None;
            let mut page_start = first;
            let mut offset = 0;
            while page_start < end && rows.first().is_some_and(|r| r.row < end) {
                let carry = text[..offset].ends_with("<secret>");
                let map_start = if carry { (page_start, 0) } else { (rows[0].row, rows[0].columns.start) };
                let tail = rows.last().unwrap();
                let page = vt.buffer_fragment(version, page_start, 128, map_start..(tail.row, tail.columns.end)).expect("selection inside locked buffer").line;
                if carry && page.cells.first().is_some_and(|cell| cell.private) { offset -= "<secret>".len(); }
                let mut cells = page.cells.as_slice();
                while let Some(row) = rows.first().filter(|r| r.row <= page.last) {
                    if row.separate { previous = None; }
                    while let Some((cell, rest)) = cells.split_first() {
                        if (cell.row, cell.columns.start) >= (row.row, row.columns.end) { break; }
                        cells = rest;
                        if cell.row != row.row || cell.columns.start < row.columns.start { continue; }
                        let hit = if cell.private { Some(usize::MAX) } else {
                            while ranges.peek().is_some_and(|r| r.end <= offset + cell.bytes.start) { ranges.next(); }
                            ranges.peek().filter(|r| r.start < offset + cell.bytes.end).map(|r| r.start)
                        };
                        if let Some(id) = hit {
                            if previous == Some(id) { let run = masked.0.last_mut().unwrap(); run.end += 1; run.width += 1; }
                            else { masked.push(index); }
                        }
                        previous = hit;
                        index += 1;
                    }
                    rows = &rows[1..];
                }
                page_start = page.last + 1;
                offset += page.text.len();
            }
        }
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
pub(crate) struct SelectionMask(Vec<MaskRun>);

struct MaskRun {
    start: usize,
    end: usize,
    width: usize,
}

impl SelectionMask {
    fn push(&mut self, index: usize) {
        if let [.., previous, last] = self.0.as_mut_slice() {
            if previous.end == last.start && previous.width == last.width {
                previous.end = last.end;
                self.0.pop();
            }
        }
        self.0.push(MaskRun { start: index, end: index + 1, width: 1 });
    }

    pub(crate) fn replacements(&self) -> impl FnMut() -> Option<&'static str> + '_ {
        let mut ranges = self.0.iter().peekable();
        let mut index = 0;
        move || {
            let at = index;
            index += 1;
            if ranges.peek().is_some_and(|range| range.end <= at) { ranges.next(); }
            ranges.peek().filter(|range| range.start <= at).map(|range| if (at - range.start).is_multiple_of(range.width) { "[redacted]" } else { "" })
        }
    }

    pub(crate) fn text(&self, vt: &aster_vt::Terminal) -> Option<String> {
        self.bounded_text(vt, usize::MAX).ok().flatten()
    }

    pub(crate) fn bounded_text(&self, vt: &aster_vt::Terminal, limit: usize) -> Result<Option<String>, ()> {
        if self.0.is_empty() {
            let text = vt.selection_text();
            return if text.as_ref().is_some_and(|s| s.len() > limit) { Err(()) } else { Ok(text) };
        }
        let mut text = String::new();
        let mut replacement = self.replacements();
        let mut overflow = false;
        vt.selected_cells_at(|entry| {
            if overflow { return; }
            let mut append = |value: &str| {
                if value.len() > limit - text.len() { overflow = true; }
                else { text.push_str(value); }
            };
            let Some((_, cell)) = entry else { return append("\n") };
            if let Some(value) = replacement() { return append(value); }
            append(cell.c.encode_utf8(&mut [0; 4]));
            for c in cell.zerowidth().unwrap_or_default() { append(c.encode_utf8(&mut [0; 4])); }
        });
        if overflow { Err(()) } else { Ok(Some(text)) }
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
        let screen = &self.panes.get(&pane)?.screen_mask;
        if screen.pending { return None; }
        let hit = screen.row(line).iter().find(|hit| hit.columns.contains(&col))?;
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
        state.screen_mask.frame(terminal, Some(self.secret_patterns.as_ref()?));
        state.screen_mask.validate(&mut terminal.lock());
        if state.screen_mask.pending { return None; }
        state.screen_mask.row(line).iter().find(|hit| hit.columns.contains(&col)).map(|hit| hit.value.clone())
    }

    pub(crate) fn selection_mask(&self, terminal: &aster_vt::Terminal) -> SelectionMask {
        self.secret_patterns.as_ref().map_or_else(Default::default, |patterns| patterns.selection(terminal))
    }

    pub(crate) fn terminal_state(&self, terminal: &crate::app::Shared) -> String {
        match &self.secret_patterns { Some(patterns) => patterns.terminal_dump(terminal), None => terminal.lock().debug_dump() }
    }

    pub(crate) fn screen_text(&self, terminal: &crate::app::Shared) -> String {
        let mut vt = terminal.lock();
        let Some(patterns) = &self.secret_patterns else { return vt.screen_text() };
        let [_, screen] = vt.dump_rows();
        let mut text = patterns.masked_rows(&mut vt, screen).join("\n");
        text.truncate(text.trim_end_matches('\n').len());
        text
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

const SCREEN_CELLS: usize = 81_920;
const SCREEN_BYTES: usize = 256 * 1024;

#[derive(Default)]
struct Capture {
    first: Option<i32>,
    next: i32,
    pem: PemState,
    partial: Option<aster_vt::buffer_text::LogicalLine>,
    visible: Vec<aster_vt::buffer_text::LogicalLine>,
    #[cfg(test)]
    rows: usize,
}

impl Capture {
    fn append(&mut self, mut page: aster_vt::buffer_text::LogicalLine) {
        self.next = page.last + 1;
        let Some(line) = self.partial.as_mut() else { self.partial = Some(page); return };
        let carry = line.text.ends_with("<secret>") && page.text.starts_with("<secret>") &&
            page.cells.first().is_some_and(|cell| cell.private && cell.bytes.start == 0);
        let overlap = if carry { "<secret>".len() } else { 0 };
        let base = line.text.len() - overlap;
        for cell in &mut page.cells {
            cell.bytes.start += base;
            cell.bytes.end += base;
        }
        line.text.push_str(&page.text[overlap..]);
        line.cells.append(&mut page.cells);
        line.last = page.last;
    }

    fn collect(&mut self, vt: &mut aster_vt::Terminal, visible: Range<i32>, screen: bool) -> bool {
        let version = vt.buffer_version();
        let Range { start: top, end: bottom } = visible;
        let mut rows = SCAN_LIMIT.min((SCREEN_CELLS / vt.size().cols).max(1));
        let mut bytes = SCREEN_BYTES;
        #[cfg(test)]
        { self.rows = 0; }
        if self.first.is_none() {
            let from = self.next;
            let first = vt.buffer_chunk_start(from, 1, rows as i32);
            self.next = first;
            if first > vt.buffer_lines().0 && from - first == rows as i32 { return false; }
            self.first = Some(first);
            (self.next, self.pem) = PemState::before(vt, first);
        }
        let first = self.first.unwrap();
        let end = if screen { bottom } else { first };
        let mut checkpoint = self.next;
        while (self.next < end || self.partial.is_some()) && rows != 0 && bytes != 0 {
            let history = self.next < first;
            let map = if history { (bottom, 0)..(bottom, 0) } else { (top, 0)..(bottom, 0) };
            let carry = self.partial.as_ref().is_some_and(|line| line.text.ends_with("<secret>"));
            let map = if carry { (self.next, 0)..(bottom.max(self.next + 1), 0) } else { map };
            let fragment = vt.buffer_fragment(version, self.next, rows, map).expect("current screen fragment");
            let count = (fragment.line.last - self.next + 1) as usize;
            rows -= count;
            bytes = bytes.saturating_sub(fragment.line.text.len());
            #[cfg(test)]
            { self.rows += count; }
            self.append(fragment.line);
            if fragment.wraps { continue; }
            let mut line = self.partial.take().unwrap();
            if history {
                self.pem.observe(&line.text);
                if self.next - checkpoint >= CHECKPOINT_INTERVAL as i32 || self.next == first || rows == 0 || bytes == 0 {
                    if let Some(inside) = self.pem.known() { vt.record_pem_checkpoint(self.next, inside); }
                    checkpoint = self.next;
                }
            } else {
                line.cells.retain(|c| (top..bottom).contains(&c.row));
                self.visible.push(line);
            }
        }
        self.next >= end && self.partial.is_none()
    }
}

struct ScreenLine {
    visible_start: usize,
    before: PemState,
    after: PemState,
    generations: Vec<u64>,
    text: std::sync::Arc<String>,
    #[cfg(test)]
    spans: Vec<Range<usize>>,
    height: usize,
    cells: Vec<Vec<CellSecret>>,
}

#[derive(Default)]
pub(crate) struct Screen {
    lines: std::collections::BTreeMap<i64, ScreenLine>,
    stamp: Option<(aster_vt::buffer_snapshot::BufferVersion, i32, bool, bool)>,
    layout: Option<(u64, bool, usize)>,
    seq: u64,
    pub(crate) pending: bool,
    view: i64,
    hidden: Vec<CellSecret>,
    capture: Capture,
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

    pub(crate) fn has_cache(&self) -> bool {
        self.stamp.is_some() || self.sticky.is_some()
    }

    fn hide(&mut self, cols: usize) {
        self.pending = true;
        if self.hidden.first().is_none_or(|hit| hit.columns.end != cols) {
            self.hidden = vec![CellSecret { columns: 0..cols, value: Secret { text: Default::default(), bytes: 0..0 } }];
        }
    }

    fn capture(&mut self, vt: &mut aster_vt::Terminal, screen: bool) -> bool {
        let top = -(vt.display_offset() as i32);
        let stamp = (vt.buffer_version(), top, screen, vt.mode().contains(aster_vt::TermMode::ALT_SCREEN));
        if self.stamp != Some(stamp) || screen && self.seq != vt.seq() {
            let layout = (vt.history_coordinates().0, stamp.3, vt.size().cols);
            if self.layout != Some(layout) { self.lines.clear(); self.layout = Some(layout); }
            self.seq = vt.seq();
            self.stamp = Some(stamp);
            self.view = vt.history_coordinates().1 + i64::from(top);
            self.capture = Capture { next: top, ..Capture::default() };
            self.generations.clear();
            if screen { self.generations.extend_from_slice(vt.row_generations()); }
        } else if !self.pending { return false; }
        if !self.capture.collect(vt, top..top + vt.size().rows as i32, screen) {
            self.hide(vt.size().cols);
            return false;
        }
        self.pending = false;
        true
    }

    pub(crate) fn frame(&mut self, terminal: &crate::app::Shared, patterns: Option<&Patterns>) {
        let ready = self.capture(&mut terminal.lock(), patterns.is_some());
        if let Some(patterns) = patterns.filter(|_| ready) { self.resolve(patterns); }
    }

    pub(crate) fn validate(&mut self, vt: &mut aster_vt::Terminal) {
        let top = -(vt.display_offset() as i32);
        if self.stamp != Some((vt.buffer_version(), top, true, vt.mode().contains(aster_vt::TermMode::ALT_SCREEN))) || self.seq != vt.seq() {
            self.stamp = None;
            self.generations.clear();
            self.generations.extend_from_slice(vt.row_generations());
            self.hide(vt.size().cols);
        }
    }

    fn resolve(&mut self, patterns: &Patterns) {
        let mut pem = self.capture.pem;
        let top = self.stamp.unwrap().1;
        let bottom = top + self.generations.len() as i32;
        let offset = self.view - i64::from(top);
        let mut keys = self.capture.visible.iter().map(|line| offset + i64::from(line.first)).peekable();
        self.lines.retain(|&key, _| {
            while keys.peek().is_some_and(|k| *k < key) { keys.next(); }
            keys.peek() == Some(&key)
        });
        for line in self.capture.visible.drain(..) {
            let row = line.first;
            let key = offset + i64::from(row);
            let height = (line.last - row + 1) as usize;
            let gens = &self.generations[(row.max(top)-top) as usize..(line.last.min(bottom-1)-top+1) as usize];
            let before = pem;
            let visible_start = (row.max(top) - row) as usize;
            if let Some(entry) = self.lines.get(&key).filter(|entry| entry.before == pem && *entry.text == line.text &&
                entry.visible_start == visible_start && entry.generations == gens && entry.height == height) {
                pem = entry.after;
                continue;
            }
            let spans = patterns.window_spans(&line.text, pem.observe(&line.text), &line.cells);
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
            self.lines.insert(key, ScreenLine { visible_start, before, after: pem, text, height, generations: gens.to_vec(), cells, #[cfg(test)] spans });
        }
    }

    pub(crate) fn row(&self, visible: usize) -> &[CellSecret] {
        if self.pending { return &self.hidden; }
        let row = self.view + visible as i64;
        self.lines.range(..=row).next_back().and_then(|(&start, entry)| entry.cells.get(((row-start) as usize).checked_sub(entry.visible_start)?)).map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
#[path = "../test/secret_mask.rs"]
mod tests;
