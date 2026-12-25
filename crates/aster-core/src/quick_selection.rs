use crate::app::{App, Drag, Effect};
use crate::i18n::t;
use crate::intervals::preferred;
use crate::links::{link_ranges, has_file_suffix};
use crate::notices::Toast;
use crate::panes::PaneId;

const KEYS: &[u8] = b"asdfghjklqwertyuiopzxcvbnm";
const MAX_TARGETS: usize = 180;

#[cfg(test)]
thread_local! { static COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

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

struct Candidate {
    start: usize,
    end: usize,
    quote: Option<usize>,
    kind: Kind,
}

impl Candidate {
    fn new(start: usize, end: usize, kind: Kind) -> Self {
        Self { start, end, quote: None, kind }
    }

    fn bounds(&self) -> (usize, usize) { (self.start, self.end) }

    fn materialize(&self, text: &str) -> String {
        #[cfg(test)]
        COPIES.set(COPIES.get() + 1);
        let Some(end) = self.quote else { return text[self.start..self.end].to_owned() };
        let mut path = String::with_capacity(self.end - self.start - 1);
        path.push_str(&text[self.start..end]);
        path.push_str(&text[end + 1..self.end]);
        path
    }
}

fn bracketed_addresses(text: &str) -> impl Iterator<Item = Candidate> + '_ {
    let mut cursor = 0;
    text.match_indices(']').filter_map(move |(at, _)| {
        let from = cursor;
        cursor = at + 1;
        let start = from + text[from..at].rfind('[')?;
        text[start + 1..at].parse::<std::net::Ipv6Addr>().ok()?;
        let mut end = at + 1;
        if let Some(port) = text[end..].strip_prefix(':') {
            let digits = port.bytes().take_while(u8::is_ascii_digit).count();
            if is_port(&port[..digits]) { end += 1 + digits; }
        }
        Some(Candidate::new(start, end, Kind::Address))
    })
}

fn extra_objects(text: &str) -> impl Iterator<Item = Candidate> + '_ {
    let separator = |c: char| c.is_whitespace() || "<>\x22'\x60|()[]{},;".contains(c);
    let mut cursor = 0;
    text.match_indices(separator).chain(std::iter::once((text.len(), ""))).filter_map(move |(end, sep)| {
        let start = cursor;
        cursor = end + sep.len();
        if start == end { return None; }
        let target = text[start..end].trim_end_matches(['.', '!', '?']);
        let path = crate::file_location::split(target).0;
        let kind = classify(target, target.chars().take(3).count(), path)?;
        Some(Candidate::new(start, start + target.len(), kind))
    })
}

fn quoted_paths(text: &str) -> impl Iterator<Item = Candidate> + '_ {
    let mut cursor = 0;
    std::iter::from_fn(move || loop {
        let open = cursor + text[cursor..].find(['\'', '"'])?;
        let start = open + 1;
        cursor = start;
        let Some(relative) = text[start..].find(char::from(text.as_bytes()[open])) else { continue };
        let end = start + relative;
        cursor = end + 1;
        for _ in 0..2 {
            let Some(number) = text[cursor..].strip_prefix(':') else { break };
            let digits = number.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 { break; }
            cursor += digits + 1;
        }
        let raw = &text[start..end];
        if !raw.contains("://") && (raw.contains(['/', '\\']) || crate::file_location::quoted_path(raw, &text[end + 1..cursor]).is_some_and(has_file_suffix)) {
            return Some(Candidate { start, end: cursor, quote: Some(end), kind: Kind::Path });
        }
    })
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

fn collect(visible: Visible, open: bool, patterns: &[regex::Regex]) -> Vec<Target> {
    let mut targets = Vec::new();
    for line in visible.lines {
        let text = &line.text;
        let limit = MAX_TARGETS - targets.len();
        let paths = preferred(quoted_paths(text), bracketed_addresses(text), Candidate::bounds);
        let links = link_ranges(text).map(|range| {
            let kind = if is_url(&text[range.clone()]) { Kind::Url } else { Kind::Path };
            Candidate::new(range.start, range.end, kind)
        });
        let explicit = preferred(paths, links, Candidate::bounds);
        let mut objects: Vec<_> = preferred(explicit, extra_objects(text), Candidate::bounds).filter(|item| {
            !open || match item.kind {
                Kind::Hash | Kind::Uuid => false,
                Kind::Address => has_port(&text[item.start..item.end]),
                _ => true,
            }
        }).take(limit).collect();
        if !open {
            for pattern in patterns {
                let matches = pattern.find_iter(text).filter(|m| !m.is_empty()).map(|m| Candidate::new(m.start(), m.end(), Kind::Pattern));
                objects = preferred(objects, matches, Candidate::bounds).take(limit).collect();
            }
        }
        let (mut byte, mut character) = (0, 0);
        for item in objects {
            character += text[byte..item.start].chars().count();
            byte = item.start;
            if let Some(&(line, column)) = line.cells.get(character) {
                targets.push(Target { line, column, label: String::new(), text: item.materialize(text), kind: item.kind });
            }
        }
        if targets.len() == MAX_TARGETS { break; }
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
            match self.open_output_path(selection.pane, target.text) {
                Some(effect) => self.push(effect),
                None => self.path_is_elsewhere(),
            }
        }
    }

    pub(crate) fn open_output_path(&self, pane: PaneId, target: String) -> Option<Effect> {
        let pane = self.panes.get(&pane).filter(|pane| pane.profile.is_local() && !pane.profile.is_wsl())?;
        let terminal = pane.terminal.lock();
        let reported_cwd = terminal.reported_cwd().map(str::to_owned);
        let initial_cwd = terminal.cwd().map(str::to_owned).or_else(|| pane.profile.cwd.clone());
        Some(Effect::OpenOutputPath { viewer: self.config.terminal.open_files_in_viewer, target, reported_cwd, initial_cwd, pid: pane.pid, editor: self.config.terminal.file_editor.clone() })
    }

    pub fn output_path_failed(&mut self) { self.path_notice(t("Could not open the selected local path")); }

    pub(crate) fn path_is_elsewhere(&mut self) { self.path_notice(t("This path belongs to another environment")); }

    fn path_notice(&mut self, text: &str) {
        let now = self.clock();
        self.tab_toast = Some(Toast::new(text.to_owned(), now, crate::app::TOAST, false));
        self.dirty = true;
    }
}

#[cfg(test)]
#[path = "../test/output_tools.rs"]
mod tests;
