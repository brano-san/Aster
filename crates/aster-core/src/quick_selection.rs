use crate::app::{App, Drag, Effect, open_target};
use crate::i18n::t;
use crate::links::{Link, find_links, has_file_suffix};
use crate::notices::Toast;
use crate::panes::PaneId;

const KEYS: &[u8] = b"asdfghjklqwertyuiopzxcvbnm";
const MAX_TARGETS: usize = 180;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Url,
    Path,
    Hash,
    Uuid,
    Address,
    Pattern,
}

pub(crate) struct Target {
    pub(crate) line: usize,
    pub(crate) column: usize,
    pub(crate) label: String,
    text: String,
    kind: Kind,
}

pub(crate) struct QuickSelection {
    pub(crate) pane: PaneId,
    pub(crate) open: bool,
    pub(crate) prefix: String,
    pub(crate) targets: Vec<Target>,
    seq: u64,
    patterns: Vec<regex::Regex>,
}

impl crate::config::Config {
    pub fn invalid_quick_select_patterns(&self) -> impl Iterator<Item = &String> {
        self.quick_select.patterns.iter().chain(self.profiles.iter().flat_map(|p| &p.quick_select_patterns))
            .filter(|pattern| regex::Regex::new(pattern).is_err())
    }
}

pub(crate) fn is_url(text: &str) -> bool {
    text.split_once("://").is_some_and(|(scheme, _)| ["http", "https", "ftp"].iter().any(|s| s.eq_ignore_ascii_case(scheme)))
}

pub(crate) fn has_port(address: &str) -> bool {
    address.rsplit_once(']').map_or_else(|| address.matches(':').count() == 1, |(_, rest)| rest.starts_with(':'))
}

pub(crate) fn address_url(address: &str) -> String {
    format!("http://{address}")
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36 && text.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() })
}

fn is_port(text: &str) -> bool {
    !text.is_empty() && text.len() <= 5 && text.bytes().all(|b| b.is_ascii_digit()) && text.parse::<u16>().is_ok_and(|port| port > 0)
}

fn is_address(text: &str) -> bool {
    let (host, port) = match text.split_once(':') {
        Some((host, port)) if host.parse::<std::net::Ipv4Addr>().is_ok() => (host, Some(port)),
        _ => (text, None),
    };
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return port.is_none_or(is_port);
    }
    text.matches(':').count() >= 2 && text.bytes().any(|b| b.is_ascii_hexdigit()) && text.parse::<std::net::Ipv6Addr>().is_ok()
}

fn classify(target: &str, count: usize, path: &str) -> Option<Kind> {
    if is_uuid(target) {
        Some(Kind::Uuid)
    } else if is_address(target) {
        Some(Kind::Address)
    } else if (7..=64).contains(&target.len()) && target.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(Kind::Hash)
    } else if !path.contains("://") && count > 2 && (path.contains(['/', '\\']) || has_file_suffix(path)) {
        Some(Kind::Path)
    } else {
        None
    }
}

fn bracketed_addresses(text: &str) -> Vec<(Link, Kind)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut opening = None;
    for (close, &ch) in chars.iter().enumerate() {
        if ch == '[' { opening = Some(close); }
        if ch != ']' { continue; }
        let Some(start) = opening.take() else { continue };
        let inner: String = chars[start + 1..close].iter().collect();
        if inner.parse::<std::net::Ipv6Addr>().is_err() { continue; }
        let mut end = close + 1;
        if chars.get(end) == Some(&':') {
            let digits: String = chars[end + 1..].iter().take_while(|c| c.is_ascii_digit()).collect();
            if is_port(&digits) {
                end += 1 + digits.len();
            }
        }
        out.push((Link { start, end, target: chars[start..end].iter().collect() }, Kind::Address));
    }
    out
}

fn extra_objects(text: &str) -> Vec<(Link, Kind)> {
    let separator = |c: char| c.is_whitespace() || "<>\x22'`|()[]{},;".contains(c);
    let mut start = 0;
    let mut out = Vec::new();
    for token in text.split(separator) {
        let target = token.trim_end_matches(['.', '!', '?']);
        let count = target.chars().count();
        let path = open_target(target);
        if let Some(kind) = classify(target, count, &path) {
            out.push((Link { start, end: start + count, target: target.into() }, kind));
        }
        start += token.chars().count() + 1;
    }
    out
}

fn quoted_paths(text: &str) -> Vec<(Link, Kind)> {
    let chars: Vec<char> = text.chars().collect();
    let mut paths = Vec::new();
    let mut cursor = 0;
    while let Some(start) = (cursor..chars.len()).find(|&i| matches!(chars[i], '\'' | '"')) {
        let quote = chars[start];
        let Some(end) = (start + 1..chars.len()).find(|&i| chars[i] == quote) else {
            cursor = start + 1;
            continue;
        };
        cursor = end + 1;
        let mut target: String = chars[start + 1..end].iter().collect();
        let mut suffix = cursor;
        for _ in 0..2 {
            if chars.get(suffix) != Some(&':') { break; }
            let digits = chars[suffix + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            if digits == 0 { break; }
            suffix += digits + 1;
        }
        target.extend(&chars[cursor..suffix]);
        let path = open_target(&target);
        if !path.contains("://") && (path.contains(['/', '\\']) || has_file_suffix(&path)) {
            paths.push((Link { start: start + 1, end: suffix, target }, Kind::Path));
        }
        cursor = suffix;
    }
    paths
}

struct Visible {
    lines: Vec<aster_vt::buffer_text::VisibleLine>,
    links: Vec<(usize, usize, String)>,
    seq: u64,
}

impl Visible {
    fn capture(terminal: &aster_vt::Terminal) -> Self {
        Self { lines: terminal.visible_logical_lines(), links: terminal.visible_hyperlinks(), seq: terminal.seq() }
    }
}

fn merge(objects: &mut Vec<(Link, Kind)>, candidates: impl IntoIterator<Item = (Link, Kind)>, limit: usize) {
    let mut candidates = candidates.into_iter().peekable();
    if candidates.peek().is_none() { return; }
    let mut previous = std::mem::take(objects).into_iter().peekable();
    for (link, kind) in candidates {
        while previous.peek().is_some_and(|(higher, _)| higher.end <= link.start) {
            objects.push(previous.next().unwrap());
            if objects.len() == limit { return; }
        }
        if previous.peek().is_none_or(|(higher, _)| higher.start >= link.end) {
            objects.push((link, kind));
            if objects.len() == limit { return; }
        }
    }
    objects.extend(previous.take(limit - objects.len()));
}

fn collect(visible: Visible, open: bool, patterns: &[regex::Regex]) -> Vec<Target> {
    let mut targets = Vec::new();
    for line in visible.lines {
        let limit = if open { usize::MAX } else { MAX_TARGETS - targets.len() };
        let mut objects = quoted_paths(&line.text);
        objects.truncate(limit);
        merge(&mut objects, bracketed_addresses(&line.text), limit);
        merge(&mut objects, find_links(&line.text).into_iter().map(|link| {
            let kind = if is_url(&link.target) { Kind::Url } else { Kind::Path };
            (link, kind)
        }), limit);
        merge(&mut objects, extra_objects(&line.text), limit);
        if !open {
            for pattern in patterns {
                let mut byte = 0;
                let mut character = 0;
                let candidates = pattern.find_iter(&line.text).filter(|m| !m.is_empty()).map(|found| {
                    let start = character + line.text[byte..found.start()].chars().count();
                    let end = start + found.as_str().chars().count();
                    byte = found.end();
                    character = end;
                    (Link { start, end, target: found.as_str().into() }, Kind::Pattern)
                });
                merge(&mut objects, candidates, limit);
            }
        }
        for (link, kind) in objects {
            if open && (matches!(kind, Kind::Hash | Kind::Uuid) || (kind == Kind::Address && !has_port(&link.target))) {
                continue;
            }
            if let Some(&(line, column)) = line.cells.get(link.start) {
                targets.push(Target { line, column, label: String::new(), text: link.target, kind });
            }
            if targets.len() == MAX_TARGETS {
                break;
            }
        }
        if targets.len() == MAX_TARGETS {
            break;
        }
    }
    for (line, column, text) in visible.links {
        let kind = if is_url(&text) { Kind::Url } else if text.starts_with("file://") { Kind::Path } else { continue };
        if let Some(target) = targets.iter_mut().find(|target| (target.line, target.column) == (line, column)) {
            target.text = text;
            target.kind = kind;
        } else if targets.len() < MAX_TARGETS {
            targets.push(Target { line, column, label: String::new(), text, kind });
        }
    }
    targets.sort_unstable_by_key(|target| (target.line, target.column));
    let multi = targets.len() > KEYS.len();
    for (index, item) in targets.iter_mut().enumerate() {
        if multi {
            item.label.push(KEYS[index / KEYS.len()] as char);
        }
        item.label.push(KEYS[index % KEYS.len()] as char);
    }
    targets
}

impl App {
    pub(crate) fn start_quick_selection(&mut self, open: bool) {
        let Some(pane) = self.focused_pane() else { return };
        let Some(terminal) = self.terminal(pane) else { return };
        let profile = &self.panes[&pane].profile;
        let profile = self.config.profiles.iter().find(|p| p.id == profile.id).unwrap_or(profile);
        let patterns: Vec<_> = self.config.quick_select.patterns.iter().chain(&profile.quick_select_patterns)
            .filter_map(|s| regex::Regex::new(s).ok()).collect();
        let visible = Visible::capture(&terminal.lock());
        let seq = visible.seq;
        let targets = collect(visible, open, &patterns);
        self.close_search();
        self.cancel_quick_selection();
        self.overlay = None;
        self.drag = Drag::None;
        self.dirty = true;
        if targets.is_empty() {
            let now = self.clock();
            self.tab_toast = Some(Toast::new(t("No selectable objects in this pane").to_owned(), now, crate::app::TOAST, false));
        } else {
            self.quick_selection = Some(QuickSelection { pane, open, prefix: String::new(), targets, seq, patterns });
        }
    }

    pub(crate) fn cancel_quick_selection(&mut self) {
        self.dirty |= self.quick_selection.take().is_some();
    }

    pub(crate) fn quick_selection_char(&mut self, ch: char) {
        let Some(selection) = &mut self.quick_selection else { return };
        selection.prefix.push(ch.to_ascii_lowercase());
        let index = selection.targets.iter().position(|target| target.label == selection.prefix);
        let Some(index) = index else {
            if !selection.targets.iter().any(|target| target.label.starts_with(&selection.prefix)) {
                selection.prefix.clear();
            }
            self.dirty = true;
            return;
        };
        let Some(mut selection) = self.quick_selection.take() else { return };
        let target = selection.targets.swap_remove(index);
        self.dirty = true;
        if self.focused_pane() != Some(selection.pane) {
            return;
        }
        let unchanged = self.terminal(selection.pane).is_some_and(|terminal| {
            let visible = {
                let vt = terminal.lock();
                if vt.seq() == selection.seq { return true; }
                Visible::capture(&vt)
            };
            let seq = visible.seq;
            collect(visible, selection.open, &selection.patterns).into_iter().any(|candidate| {
                candidate.line == target.line && candidate.column == target.column && candidate.text == target.text && candidate.kind == target.kind
            }) && terminal.lock().seq() == seq
        });
        if !unchanged {
            let now = self.clock();
            self.tab_toast = Some(Toast::new(t("Output changed. Select again.").to_owned(), now, crate::app::TOAST, false));
            return;
        }
        if !selection.open {
            let text = match (&self.secret_patterns, self.terminal(selection.pane)) {
                (Some(patterns), Some(terminal)) => patterns.fragment(&terminal.lock(), target.line, target.column, &target.text),
                _ => target.text,
            };
            self.push(Effect::SetPrimarySelection(text.clone()));
            self.push(Effect::SetClipboard(text));
        } else if target.kind == Kind::Url {
            self.push(Effect::Open(target.text));
        } else if target.kind == Kind::Address {
            self.push(Effect::Open(address_url(&target.text)));
        } else {
            let Some(effect) = self.open_output_path(selection.pane, target.text) else {
                let now = self.clock();
                self.tab_toast = Some(Toast::new(t("This path belongs to another environment").to_owned(), now, crate::app::TOAST, false));
                return;
            };
            self.push(effect);
        }
    }

    pub(crate) fn open_output_path(&self, pane: PaneId, target: String) -> Option<Effect> {
        let pane = self.panes.get(&pane).filter(|pane| pane.profile.is_local() && !pane.profile.is_wsl())?;
        let terminal = pane.terminal.lock();
        let reported_cwd = terminal.reported_cwd().map(str::to_owned);
        let initial_cwd = terminal.cwd().map(str::to_owned).or_else(|| pane.profile.cwd.clone());
        Some(Effect::OpenOutputPath { viewer: self.config.terminal.open_files_in_viewer, target, reported_cwd, initial_cwd, pid: pane.pid, editor: self.config.terminal.file_editor.clone() })
    }

    pub fn output_path_failed(&mut self) {
        let now = self.clock();
        self.tab_toast = Some(Toast::new(t("Could not open the selected local path").to_owned(), now, crate::app::TOAST, false));
        self.dirty = true;
    }
}

#[cfg(test)]
#[path = "../test/output_tools.rs"]
mod tests;
