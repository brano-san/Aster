use crate::app::{App, Effect, TOAST};
use crate::background::Bitmap;
use crate::i18n::tf;
use crate::input::{Key, Mods};
use crate::panes::PaneId;
use aster_gfx::render::Rect;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "source", rename_all = "lowercase")]
pub enum SavedFile {
    Git { root: PathBuf },
    Local { path: PathBuf },
    Remote { profile: String, host: String, path: String, #[serde(default, skip_serializing_if = "Option::is_none")] transient: Option<Box<crate::profile::Profile>> },
}

#[derive(Debug, PartialEq, Eq)]
pub enum FileError {
    Image,
    TextLimit,
    PreviewImageLimit,
    PreviewTextLimit,
    Binary,
    RegularFile,
    FileLimit(usize),
    RemoteLimit(u64),
    Io(String),
}

impl FileError {
    pub fn message(&self) -> String {
        use crate::i18n::t;
        match self {
            Self::Image => t("Could not decode the image").into(),
            Self::TextLimit => t("Text file exceeds 8 MiB").into(),
            Self::PreviewImageLimit => t("Image preview exceeds 4 MiB").into(),
            Self::PreviewTextLimit => t("Text preview exceeds 256 KiB").into(),
            Self::Binary => t("Binary files cannot be previewed as text").into(),
            Self::RegularFile => t("Choose a regular file").into(),
            Self::FileLimit(limit) => tf("File exceeds {limit} MiB", &[("limit", &limit.to_string())]),
            Self::RemoteLimit(limit) => tf("File exceeds {limit} KiB", &[("limit", &limit.to_string())]),
            Self::Io(reason) => reason.clone(),
        }
    }
}

pub const TEXT_LIMIT: usize = 8 * 1024 * 1024;
const IMAGE_KEY: u64 = 1 << 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Local(PathBuf),
    Remote { pane: PaneId, path: String },
}

impl Source {
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Local(path) => path.file_name().and_then(|n| n.to_str()).unwrap_or_default(),
            Self::Remote { path, .. } => path.rsplit('/').next().unwrap_or(path),
        }
    }

    fn relative(&self, link: &str) -> Self {
        match self {
            Self::Local(path) => Self::Local(path.parent().unwrap_or(Path::new("")).join(link)),
            Self::Remote { pane, path } => {
                let base = path.rsplit_once('/').map_or("", |(base, _)| base);
                Self::Remote { pane: *pane, path: if link.starts_with('/') { link.into() } else { format!("{base}/{link}") } }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Style { Plain, Body, Heading(u8), Bullet, Code, Fence(usize) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Line { from: u32, to: u32, tag: u32 }

impl Line {
    const BODY: u32 = 0;
    const BULLET: u32 = 7;
    const CODE: u32 = 8;
    const FENCE: u32 = 9;

    fn style(self) -> Style {
        match self.tag {
            Self::BODY => Style::Body,
            Self::BULLET => Style::Bullet,
            Self::CODE => Style::Code,
            1..=6 => Style::Heading(self.tag as u8),
            index => Style::Fence((index - Self::FENCE) as usize),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Lines {
    Plain(Vec<u32>),
    Markdown(Vec<Line>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct DocumentText { text: String, lines: Lines, blocks: Vec<CodeBlock> }

#[derive(Debug, PartialEq, Eq)]
struct CodeBlock {
    range: std::ops::Range<usize>,
    console: bool,
}

fn console_commands(text: &str) -> String {
    text.lines().filter_map(|line| {
        let line = line.trim_start();
        ["$ ", "# ", "> "].iter().find_map(|prefix| line.strip_prefix(prefix))
            .or_else(|| line.strip_prefix("PS ")?.split_once("> ").map(|(_, command)| command))
    }).collect::<Vec<_>>().join("\n")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockAction { Copy, Insert, Run }

pub(crate) fn shell_block(language: &str) -> bool {
    ["sh", "bash", "zsh", "fish", "powershell", "pwsh", "console", "shell", "cmd"].iter().any(|name| language.eq_ignore_ascii_case(name))
}

impl DocumentText {
    pub(crate) fn len(&self) -> usize {
        match &self.lines {
            Lines::Plain(offsets) => offsets.len(),
            Lines::Markdown(lines) => lines.len(),
        }
    }

    pub(crate) fn line(&self, at: usize) -> Option<(Style, &str)> {
        match &self.lines {
            Lines::Plain(offsets) => {
                let from = *offsets.get(at)? as usize;
                let to = offsets.get(at + 1).map_or(self.text.len(), |&next| next as usize - 1);
                Some((Style::Plain, self.text[from..to].trim_end_matches('\r')))
            }
            Lines::Markdown(lines) => {
                let line = lines.get(at)?;
                Some((line.style(), &self.text[line.from as usize..line.to as usize]))
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Document { Text(DocumentText), Image(Bitmap) }

impl Document {
    pub fn from_text(text: String, markdown: bool) -> Self {
        assert!(u32::try_from(text.len()).is_ok());
        let count = text.bytes().filter(|&b| b == b'\n').count() + 1;
        if !markdown {
            let mut offsets = Vec::with_capacity(count);
            offsets.push(0);
            offsets.extend(text.match_indices('\n').map(|(i, _)| (i + 1) as u32));
            return Self::Text(DocumentText { text, lines: Lines::Plain(offsets), blocks: Vec::new() });
        }
        let mut lines = Vec::with_capacity(count);
        let mut offset = 0;
        let mut fence = None;
        let mut blocks = Vec::new();
        for line in text.split('\n') {
            let raw = line.trim_end_matches('\r');
            let mut shown = raw;
            let tag;
            let trimmed = raw.trim_start();
            let marker = trimmed.as_bytes().first().copied().filter(|c| matches!(c, b'`' | b'~'));
            let n = trimmed.bytes().take_while(|c| Some(*c) == marker).count();
            if marker.is_some() && n >= 3 && (fence.is_none() || fence.is_some_and(|(m, len)| Some(m) == marker && n >= len && trimmed[n..].trim().is_empty())) {
                if fence.take().is_none() {
                    let language = trimmed[n..].split_whitespace().next().unwrap_or("");
                    let from = offset + (trimmed.as_ptr() as usize - raw.as_ptr() as usize) + n + trimmed[n..].len() - trimmed[n..].trim_start().len();
                    let start = (offset + line.len() + 1).min(text.len());
                    lines.push(Line { from: from as u32, to: (from+language.len()) as u32, tag: Line::FENCE + blocks.len() as u32 });
                    blocks.push(CodeBlock { range: start..start, console: language.eq_ignore_ascii_case("console") });
                    fence = marker.map(|m| (m, n));
                }
                offset += line.len() + 1;
                continue;
            }
            if fence.is_some() { tag = Line::CODE; blocks.last_mut().unwrap().range.end = offset + raw.len(); } else {
                let level = trimmed.bytes().take_while(|c| *c == b'#').count();
                if (1..=6).contains(&level) && trimmed[level..].starts_with(' ') {
                    tag = level as u32;
                    shown = trimmed[level..].trim_start();
                } else if let Some(item) = ["- ", "* ", "+ "].iter().find_map(|prefix| trimmed.strip_prefix(prefix)) {
                    tag = Line::BULLET;
                    shown = item;
                } else { tag = Line::BODY; }
            }
            let from = offset + (shown.as_ptr() as usize - raw.as_ptr() as usize);
            lines.push(Line { from: from as u32, to: (from + shown.len()) as u32, tag });
            offset += line.len() + 1;
        }
        Self::Text(DocumentText { text, lines: Lines::Markdown(lines), blocks })
    }
}

pub(crate) fn next_link(text: &str) -> Option<(&str, &str, &str, &str)> {
    let open = text.find('[')?;
    let label = &text[open + 1..];
    let middle = label.find("](")?;
    let address = &label[middle + 2..];
    let close = address.find(')')?;
    Some((&text[..open], &label[..middle], &address[..close], &address[close + 1..]))
}

pub(crate) struct Viewer {
    pub(crate) image_failed: bool,
    pub(crate) connection: std::sync::Weak<crate::viewer_requests::Connection>,
    pub(crate) remote_generation: Option<u64>,
    pub source: Source,
    pub document: Arc<Document>,
    pub top: usize,
    pub left: usize,
    pub page: usize,
    pub zoom: f32,
    pub links: Vec<(Rect, usize, std::ops::Range<usize>)>,
    pub origin: Option<PaneId>,
    pub buttons: Vec<(Rect, usize, BlockAction)>,
}

impl Viewer {
    pub fn image_key(pane: PaneId) -> u64 { IMAGE_KEY | pane }

    pub fn scroll(&mut self, amount: isize) {
        if let Document::Text(text) = &*self.document {
            self.top = self.top.saturating_add_signed(amount).min(text.len().saturating_sub(self.page.max(1)));
        }
    }
}

impl App {
    pub fn request_file_view(&mut self, path: PathBuf) { self.push(Effect::ViewFile { path, target: None }); }

    pub(crate) fn remember_viewer_source(&mut self, pane: PaneId, source: &Source) {
        if !self.saved_files.contains_key(&pane) {
            let saved = match source {
                Source::Local(path) => Some(SavedFile::Local { path: path.clone() }),
                Source::Remote { pane, path } => self.panes.get(pane).filter(|p| !p.profile.private).and_then(|p| {
                    Some(SavedFile::Remote { profile: p.source_profile.id.clone(), host: p.profile.ssh.clone()?, path: path.clone(), transient: (!self.profiles.iter().any(|source| source.id == p.source_profile.id)).then(|| Box::new(p.source_profile.clone())) })
                }),
            };
            if let Some(saved) = saved { self.saved_files.insert(pane, saved); }
        }
    }

    pub(crate) fn install_file_view(&mut self, pane: PaneId, source: Source, document: Arc<Document>, line: Option<usize>) {
        self.remember_viewer_source(pane, &source);
        let origin = match &source { Source::Remote { pane, .. } => Some(*pane), Source::Local(_) => self.block_origin() };
        let remote_generation = origin.and_then(|id| self.panes.get(&id).map(|p| p.generation));
        let connection = match source {
            Source::Remote { pane: owner, .. } if self.panes.contains_key(&owner) => self.viewer_connection(owner),
            _ => Default::default(),
        };
        self.file_viewers.insert(pane, Viewer { origin, connection, remote_generation, image_failed: false, buttons: Vec::new(), source, document, top: line.unwrap_or(1).saturating_sub(1), left: 0, page: 1, zoom: 1.0, links: Vec::new() });
    }

    pub fn file_view_loaded(&mut self, source: Source, result: Result<Arc<Document>, String>, line: Option<usize>, target: Option<PaneId>) {
        self.file_view_from(source, result, line, target, self.block_origin());
    }

    pub fn file_view_from(&mut self, source: Source, result: Result<Arc<Document>, String>, line: Option<usize>, target: Option<PaneId>, origin: Option<PaneId>) {
        if target.is_some_and(|p| !self.panes.get(&p).is_some_and(|p| p.profile.viewer)) { return; }
        match result {
            Ok(document) => {
                let id = target.unwrap_or_else(|| self.open_view(source.name().to_owned(), "", None));
                let local = matches!(source, Source::Local(_));
                self.install_file_view(id, source, document, line);
                if local { self.file_viewers.get_mut(&id).unwrap().origin = origin; }
            }
            Err(error) => {
                let message = tf("Could not open {file}: {error}", &[("file", source.name()), ("error", &error)]);
                if let Some(id) = target { self.install_file_view(id, source, Arc::new(Document::from_text(message.clone(), false)), None); }
                self.toast(message, TOAST);
            }
        }
        self.dirty = true;
    }

    pub(crate) fn restore_file_view(&mut self, saved: &SavedFile) -> PaneId {
        let id = match saved {
            SavedFile::Git { root } => {
                let id = self.new_viewer(crate::i18n::t("Show Git changes").into(), "");
                self.init_git_view(id, crate::git_diff::Target { cwd: Some(root.clone()), pid: None, fallback: None }, true);
                id
            }
            SavedFile::Local { path } => {
                let id = self.new_viewer(path.file_name().unwrap_or_default().to_string_lossy().into_owned(), "");
                self.push(Effect::ViewFile { path: path.clone(), target: Some(id) });
                id
            }
            SavedFile::Remote { profile, host, path, transient } => {
                let title = path.rsplit('/').next().unwrap_or(path).to_owned();
                let source = self.profiles.iter().find(|p| &p.id == profile && p.ssh.as_ref() == Some(host)).cloned();
                let source = source.or_else(|| self.panes.values().find(|p| &p.source_profile.id == profile && p.profile.ssh.as_ref() == Some(host)).map(|p| p.source_profile.clone()));
                let source = source.or_else(|| transient.as_deref().filter(|p| &p.id == profile && p.ssh.as_ref() == Some(host)).cloned());
                if let Some(mut profile) = source.filter(|_| self.config.ssh.client == crate::config::SshClient::Native) {
                    profile.viewer = true;
                    profile.private = true;
                    profile.hold = true;
                    let id = self.new_pane_in(profile, None);
                    self.panes.get_mut(&id).unwrap().name = Some(title);
                    self.restored_file_connections.push(id);
                    id
                } else {
                    self.new_viewer(title, &tf("Profile unavailable: {profile}", &[("profile", profile)]))
                }
            }
        };
        self.saved_files.insert(id, saved.clone());
        id
    }

    pub(crate) fn bind_restored_file_connections(&mut self) {
        for target in std::mem::take(&mut self.restored_file_connections) {
            let Some(SavedFile::Remote { profile, host, path, .. }) = self.saved_files.get(&target) else { continue };
            let peer = self.panes.iter().find(|(_, p)| !p.profile.viewer && !p.profile.private && !p.disconnected && p.exited.is_none()
                && &p.source_profile.id == profile && p.profile.ssh.as_ref() == Some(host));
            let Some((&source, peer)) = peer else { continue };
            let pending = peer.pending.is_some();
            let ready = self.ssh_forwards.contains_key(&source) && !peer.ssh_connecting && !pending;
            if pending && !self.background_launches.contains(&source) { self.background_launches.push(source); }
            if let Some(viewer) = self.panes.get_mut(&target) {
                viewer.pending = None;
                viewer.exited = Some(None);
            }
            self.wait_viewer_document(source, target, path.clone());
            if ready { self.load_connected_viewer(source); }
        }
    }

    pub(crate) fn abandon_file_reads(&mut self, pane: PaneId) {
        self.viewer_reads.remove(&pane);
        self.viewer_requests.cancel(pane);
        self.poll_viewer_requests();
    }

    pub(crate) fn load_connected_viewer(&mut self, pane: PaneId) {
        self.start_viewer_reads(pane);
        if self.file_viewers.contains_key(&pane) || !self.viewer_reads.insert(pane) { return; }
        if let Some(SavedFile::Remote { path, .. }) = self.saved_files.get(&pane) {
            self.push(Effect::Files { pane, request: crate::files::FileRequest::View { remote: path.clone(), preview: false, target: Some(pane) } });
        } else { self.viewer_reads.remove(&pane); }
    }

    pub(crate) fn viewer_key(&mut self, key: Key, mods: Mods) -> bool {
        if mods.ctrl || mods.alt || mods.meta { return false; }
        let Some(view) = self.focused_pane().and_then(|p| self.file_viewers.get_mut(&p)) else { return false };
        match key {
            Key::PageDown => view.scroll(view.page as isize),
            Key::PageUp => view.scroll(-(view.page as isize)),
            Key::Down => view.scroll(1),
            Key::Up => view.scroll(-1),
            Key::Home => view.top = 0,
            Key::End => view.scroll(isize::MAX),
            Key::Right => view.left = view.left.saturating_add(4),
            Key::Left => view.left = view.left.saturating_sub(4),
            _ => return false,
        }
        self.dirty = true;
        true
    }

    fn block_target(&self, origin: Option<PaneId>) -> Option<PaneId> {
        let live = |id: &PaneId| self.panes.get(id).is_some_and(|p| !p.profile.viewer && !p.disconnected && p.exited.is_none())
            && self.tabs.iter().any(|t| t.root.contains(*id));
        origin.filter(live).or_else(|| {
            let rank = self.mru.ranks();
            self.tabs.iter().filter_map(|tab| {
                let id = Some(tab.focus).filter(live).or_else(|| tab.root.panes().into_iter().find(live))?;
                Some((rank(tab.key), id))
            }).min().map(|(_, id)| id)
        })
    }

    pub fn block_origin(&self) -> Option<PaneId> {
        let focused = self.focused_pane();
        self.block_target(focused.and_then(|id| self.file_viewers.get(&id).and_then(|v| v.origin).or(Some(id))))
    }

    pub(crate) fn block_target_ready(&mut self, id: PaneId, generation: u64) -> bool {
        let ready = self.panes.get(&id).is_some_and(|p| {
            if p.generation != generation || p.exited.is_some() || p.disconnected { return false; }
            let vt = p.terminal.lock();
            !vt.mode().contains(aster_vt::TermMode::ALT_SCREEN) && !vt.shell_command_running()
        }) && self.cli_send_policy(id, false).is_some();
        if !ready { self.toast(crate::i18n::t("The target pane is not ready for commands").into(), TOAST); }
        ready
    }

    pub(crate) fn use_code_block(&mut self, pane: PaneId, block: usize, action: BlockAction) {
        let Some(view) = self.file_viewers.get(&pane) else { return };
        let Document::Text(doc) = &*view.document else { return };
        let Some(block) = doc.blocks.get(block) else { return };
        let source = &doc.text[block.range.clone()];
        let text = if block.console { console_commands(source) } else { source.to_owned() };
        if block.console && text.trim().is_empty() { return self.toast(crate::i18n::t("No commands in this block").into(), TOAST); }
        if action == BlockAction::Copy { self.push(Effect::SetClipboard(self.redact_output(text))); return; }
        let target = match view.source {
            Source::Local(_) => self.block_target(view.origin),
            Source::Remote { pane, .. } => self.block_target(Some(pane))
                .filter(|&id| id == pane && Some(self.panes[&id].generation) == view.remote_generation),
        };
        let Some(id) = target else {
            return self.toast(crate::i18n::t("No terminal pane available").into(), TOAST);
        };
        let generation = self.panes[&id].generation;
        if !self.block_target_ready(id, generation) { return; }
        let p = &self.panes[&id];
        if action == BlockAction::Run {
            self.ask_block_run(id, generation, text);
        } else {
            let bracketed = self.config.terminal.bracketed_paste && p.terminal.lock().mode().contains(aster_vt::TermMode::BRACKETED_PASTE);
            self.focus_block_target(id);
            if !bracketed && text.contains(['\n','\r']) {
                self.edit_paste(text, vec![id], false);
                if let Some(editor) = &mut self.paste_editor { editor.block_generation = Some(generation); }
            }
            else { self.send_paste(id, &text, 0, 0); }
        }
    }

    pub(crate) fn focus_block_target(&mut self, id: PaneId) -> bool {
        let Some(index) = self.tabs.iter().position(|tab| tab.root.contains(id)) else { return false };
        self.activate(index);
        self.focus_pane(id);
        true
    }

    pub(crate) fn viewer_click(&mut self, pane: PaneId, x: f32, y: f32) {
        self.focus_pane(pane);
        let Some(viewer) = self.file_viewers.get(&pane) else { return };
        if let Some(&(_, block, action)) = viewer.buttons.iter().find(|(r, _, _)| r.contains(x, y)) {
            return self.use_code_block(pane, block, action);
        }
        let Some((_, row, bytes)) = viewer.links.iter().find(|(r, _, _)| r.contains(x, y)) else { return };
        let Document::Text(document) = viewer.document.as_ref() else { return };
        let Some(link) = document.line(*row).and_then(|(_, text)| text.get(bytes.clone())) else { return };
        if link.starts_with("https://") || link.starts_with("http://") || link.starts_with("mailto:") {
            self.push(Effect::Open(link.to_owned()));
        } else if !link.contains("://") && !link.starts_with('#') {
            match viewer.source.relative(link) {
                Source::Local(path) => self.request_file_view(path),
                Source::Remote { pane: owner, path } => self.open_remote_link(pane, owner, path),
            }
        }
    }
}

#[cfg(test)]
#[path = "../test/file_viewer.rs"]
mod tests;
