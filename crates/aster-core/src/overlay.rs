use crate::fuzzy::Query;
use crate::i18n::{t, tf};
use crate::panes::PaneId;
use crate::quick_connect::{Provider, QuickTarget};
use std::ops::Range;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayKind {
    Commands,
    Parameters,
    MacroConfirm,
    TransferCollision(u64),
    RenameSnippet,
    DeleteSnippet,
    TypeSecret(PaneId),
    EnvSets(PaneId),
    Tabs,
    SessionSearch,
    FindFile(PaneId),
    Sessions,
    SessionActions,
    KillSession,
    OpenGroup,
    CrashRecovery,
    CrashReport,
    Workspaces,
    DeleteWorkspace,
    WorkspaceProfile,
    WorkspaceColor,
    PaneWindows(PaneId),
    ExtensionPermissions,
    HttpsConflict,
    WorkspaceName { rename: bool },
    SnapshotName,
    AllWindowsSnapshotName,
    SnippetName,
    CommandHistory(PaneId),
    Matches(PaneId),
    SavedCommands(PaneId),
    CommandOutput(PaneId, u64),
    Profiles,
    TabProfiles,
    PaneProfile(PaneId),
    ProfileCreate,
    ProfileTemplates,
    ProfileIcons,
    Schemes,
    ImportSchemes,
    TerminalImport(u64),
    TabColors,
    SerialPort(PaneId),
    SerialSpeed(PaneId),
    SshKeys(u64),
    SshPorts(PaneId),
}

impl OverlayKind {
    pub(crate) fn pane(self) -> Option<PaneId> {
        match self {
            Self::TypeSecret(pane) | Self::EnvSets(pane) | Self::FindFile(pane) | Self::PaneWindows(pane) | Self::CommandHistory(pane) | Self::Matches(pane)
                | Self::SavedCommands(pane) | Self::CommandOutput(pane, _) | Self::PaneProfile(pane) | Self::SerialPort(pane) | Self::SerialSpeed(pane) | Self::SshPorts(pane) => Some(pane),
            Self::Commands | Self::Parameters | Self::MacroConfirm | Self::TransferCollision(_) | Self::RenameSnippet | Self::DeleteSnippet | Self::Tabs | Self::SessionSearch
                | Self::Sessions | Self::SessionActions | Self::KillSession | Self::OpenGroup | Self::CrashRecovery | Self::CrashReport | Self::Workspaces | Self::DeleteWorkspace
                | Self::WorkspaceProfile | Self::WorkspaceColor | Self::ExtensionPermissions | Self::HttpsConflict | Self::WorkspaceName { .. } | Self::SnapshotName
                | Self::AllWindowsSnapshotName | Self::SnippetName | Self::Profiles | Self::TabProfiles | Self::ProfileCreate | Self::ProfileTemplates | Self::ProfileIcons
                | Self::Schemes | Self::ImportSchemes | Self::TerminalImport(_) | Self::TabColors | Self::SshKeys(_) => None,
        }
    }

    pub(crate) fn is_profile_picker(self) -> bool {
        matches!(self, Self::Profiles | Self::TabProfiles | Self::PaneProfile(_))
    }

    pub(crate) fn scrolls_smoothly(self) -> bool {
        self.is_profile_picker() || self.has_detail_rows() || matches!(self, Self::Sessions | Self::Commands | Self::Schemes | Self::ImportSchemes | Self::TerminalImport(_) | Self::Workspaces | Self::DeleteWorkspace)
    }

    pub(crate) fn searches_output(self) -> bool {
        matches!(self, Self::SessionSearch | Self::CommandOutput(..))
    }

    pub(crate) fn has_detail_rows(self) -> bool {
        self.searches_output() || matches!(self, Self::FindFile(_) | Self::CommandHistory(_) | Self::Matches(_) | Self::SavedCommands(_))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum PickAction {
    #[default]
    Value,
    Profile(crate::picker::Role),
    Environment(crate::ui_target::Target<usize>),
    Macro(crate::ui_target::Target<usize>),
    OpenSnapshot(crate::ui_target::Target<String>),
    ForgetSnapshot(crate::ui_target::Target<String>),
    SearchSettings,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CommandSection {
    Project,
    Static,
    Dynamic,
    #[default]
    Rest,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pick {
    pub(crate) section: CommandSection,
    pub(crate) action: PickAction,
    pub label: String,
    pub(crate) source_label: String,
    pub(crate) collected: Option<std::sync::Arc<str>>,
    pub hint: String,
    pub(crate) note: String,
    pub value: String,
    pub group: String,
    pub rank: u32,
    pub badge: String,
    pub tint: Option<u32>,
    pub(crate) default_profile: bool,
    pub(crate) disabled: bool,
}

impl Pick {
    pub(crate) fn display_label(&self) -> &str { self.collected.as_deref().unwrap_or(&self.label) }
}

#[derive(Clone, Debug)]
pub struct Overlay {
    pub kind: OverlayKind,
    pub(crate) opened_at: Instant,
    pub items: Vec<Pick>,
    pub query: String,
    prepared: Query,
    score_only: bool,
    scores: Vec<i32>,
    pub shown: Vec<(usize, Vec<Range<usize>>)>,
    pub(crate) list_layout: std::cell::RefCell<Option<std::sync::Arc<crate::overlay_list::OverlayList>>>,
    pub selected: usize,
    pub scroll: usize,
    pub(crate) scroll_offset: Option<crate::overlay_list::Position>,
    pub(crate) terminal_import: Option<std::sync::Arc<crate::terminal_import::Preview>>,
    pub(crate) scheme_import: Option<std::sync::Arc<crate::scheme_transfer::ImportPreview>>,
    pub(crate) workspace_target: Option<crate::workspace_panel::Id>,
    pub(crate) finder: Option<crate::file_finder::Finder>,
    pub(crate) history_seq: u64,
    pub(crate) history: Option<crate::command_history::HistorySearch>,
    pub(crate) project: Option<crate::project_commands::Project>,
    pub(crate) extension_grant: Option<crate::extensions::Grant>,
    pub(crate) question: Option<String>,
    pub(crate) parameters: Option<crate::parameters::Form>,
    pub(crate) snippet_text: Option<String>,
    pub(crate) profile_group: Option<String>,
    pub(crate) group_members: Vec<String>,
    pub(crate) profile_section: Option<crate::picker::ProfileSection>,
    quick_provider: Option<Provider>,
    quick_ssh: bool,
    offers_settings: bool,
    base: usize,
}

pub const QUICK: &str = "quick:";
pub const MANAGE: &str = "manage:";
pub const CLEAR_RECENT: &str = "clear-recent:";

pub const VISIBLE: usize = 12;

const SERIAL_SPEEDS: &[u32] = &[110, 300, 1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600, 1500000];

fn speed_pick(baud: u32) -> Pick {
    let value = baud.to_string();
    Pick { label: value.clone(), value, ..Pick::default() }
}

fn quick_pick(label: String, kind: &str, value: String) -> Pick {
    Pick { action: PickAction::Profile(crate::picker::Role::Quick), label, hint: kind.to_owned(), value, group: t("Connect").to_owned(), badge: "\u{2192}".into(), ..Pick::default() }
}

impl Overlay {
    pub(crate) fn tab_anchor(&self, button: aster_gfx::render::Rect) -> Option<aster_gfx::render::Rect> {
        (self.kind == OverlayKind::TabProfiles && button.w > 0.0 && button.h > 0.0).then_some(button)
    }

    pub fn new(kind: OverlayKind, items: Vec<Pick>) -> Self {
        let base = items.len();
        let mut o = Self { kind, opened_at: Instant::now(), items, query: String::new(), prepared: Query::default(), score_only: false, scores: Vec::new(), shown: Vec::new(), list_layout: Default::default(), selected: 0, scroll: 0, scroll_offset: None, scheme_import: None, terminal_import: None, question: None, extension_grant: None, parameters: None, project: None, workspace_target: None, finder: None, history_seq: 0, history: None, snippet_text: None, profile_section: None, profile_group: None, group_members: Vec::new(), quick_provider: None, quick_ssh: false, offers_settings: false, base };
        o.refilter();
        o
    }

    pub(crate) fn opened(mut self, now: Instant) -> Self {
        self.opened_at = now;
        self.score_only = true;
        self
    }

    pub fn with_quick_connect(mut self, provider: Option<Provider>, ssh_available: bool) -> Self {
        self.quick_provider = provider;
        self.quick_ssh = ssh_available;
        self.refilter();
        self
    }

    pub(crate) fn with_settings_search(mut self) -> Self {
        self.offers_settings = true;
        self
    }

    pub(crate) fn quick_provider(&self) -> Option<Provider> {
        self.quick_provider
    }

    pub fn serial_speed(pane: PaneId) -> Self {
        Self::new(OverlayKind::SerialSpeed(pane), SERIAL_SPEEDS.iter().copied().map(speed_pick).collect())
    }

    pub fn placeholder(&self) -> &str {
        match self.kind {
            OverlayKind::HttpsConflict => t("The remote configuration changed"),
            OverlayKind::ExtensionPermissions | OverlayKind::MacroConfirm | OverlayKind::TransferCollision(_) | OverlayKind::DeleteSnippet => self.question.as_deref().unwrap_or_default(),
            OverlayKind::Parameters => t("Parameter value"),
            OverlayKind::Commands => t("Type a command"),
            OverlayKind::EnvSets(_) => t("Select an environment set"),
            OverlayKind::TypeSecret(_) => t("Select a secret to type"),
            OverlayKind::Tabs => t("Find a tab"),
            OverlayKind::FindFile(_) => t("Find file or type > to search contents"),
            OverlayKind::SessionSearch => t("Find in open sessions"),
            OverlayKind::Sessions => t("Sessions"),
            OverlayKind::CrashRecovery => t("Aster crashed twice in a row. Start without extensions?"),
            OverlayKind::CrashReport => t("Aster closed unexpectedly"),
            OverlayKind::SessionActions => t("Session actions"),
            OverlayKind::OpenGroup | OverlayKind::KillSession => self.question.as_deref().unwrap_or_default(),
            OverlayKind::Workspaces => t("Select a workspace"),
            OverlayKind::PaneWindows(_) => t("Move pane to window"),
            OverlayKind::WorkspaceProfile => t("Set workspace default profile"),
            OverlayKind::WorkspaceColor => t("Set workspace color"),
            OverlayKind::DeleteWorkspace => t("Select a workspace to delete"),
            OverlayKind::WorkspaceName { .. } => t("Enter a workspace name"),
            OverlayKind::AllWindowsSnapshotName | OverlayKind::SnapshotName => crate::snapshots::name_placeholder(),
            OverlayKind::SnippetName | OverlayKind::RenameSnippet => t("Enter a snippet name"),
            OverlayKind::CommandHistory(_) => t("Find a command"),
            OverlayKind::SavedCommands(_) => t("Search command history"),
            OverlayKind::Matches(_) => t("Search collected matches"),
            OverlayKind::CommandOutput(..) => t("Find in this command’s output"),
            OverlayKind::Profiles => t("Select a profile or enter an address"),
            OverlayKind::TabProfiles => t("Select a profile for the new tab"),
            OverlayKind::PaneProfile(_) => t("Select a profile for this pane"),
            OverlayKind::ProfileCreate => t("Create"),
            OverlayKind::ProfileTemplates => t("Select a profile template"),
            OverlayKind::ProfileIcons => t("Search profile icons"),
            OverlayKind::TerminalImport(_) => t("Import from a terminal configuration file"),
            OverlayKind::ImportSchemes => t("Filter color schemes to import"),
            OverlayKind::Schemes => t("Select a color scheme"),
            OverlayKind::TabColors => t("Select a tab color"),
            OverlayKind::SerialPort(_) => t("Select a serial port"),
            OverlayKind::SerialSpeed(_) => t("Select or enter the serial port speed"),
            OverlayKind::SshKeys(_) => t("Choose a private key"),
            OverlayKind::SshPorts(_) => t("SSH port forwards"),
        }
    }

    fn refilter(&mut self) {
        self.list_layout.get_mut().take();
        self.scroll_offset = None;
        if let Some(finder) = &mut self.finder {
            if finder.edit(&self.query) { self.items.clear(); self.shown.clear(); self.selected = 0; self.scroll = 0; }
            return;
        }
        if let Some(form) = &mut self.parameters {
            let (active, rows) = form.edit(&self.query);
            self.items = rows;
            self.shown = (0..self.items.len()).map(|i| (i, Vec::new())).collect();
            self.select(active);
            return;
        }
        if let Some(history) = &mut self.history {
            history.filter(&self.query, &mut self.items, &mut self.shown);
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        self.items.truncate(self.base);
        if let Some(label) = match self.kind {
            OverlayKind::WorkspaceName { rename: true } => Some(t("Rename workspace")),
            OverlayKind::WorkspaceName { rename: false } => Some(t("Create workspace")),
            OverlayKind::AllWindowsSnapshotName => Some(t("Save all windows as a snapshot")),
            OverlayKind::SnapshotName => Some(t("Save window snapshot")),
            OverlayKind::RenameSnippet => Some(t("Rename")),
            OverlayKind::SnippetName => Some(t("Save snippet")),
            _ => None,
        } {
            let name = self.query.trim();
            self.shown.clear();
            self.selected = 0;
            self.scroll = 0;
            if !name.is_empty() {
                self.shown.push((self.items.len(), Vec::new()));
                self.items.push(Pick { label: label.into(), value: name.into(), ..Pick::default() });
            }
            return;
        }
        if self.kind.searches_output() {
            self.shown = (0..self.items.len()).map(|index| (index, Vec::new())).collect();
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        if matches!(self.kind, OverlayKind::SerialSpeed(_)) {
            self.filter_serial_speeds();
            return;
        }
        let commands = matches!(self.kind, OverlayKind::Commands | OverlayKind::Tabs);
        let profiles = self.kind.is_profile_picker();
        self.prepared.reset(&self.query);
        let query = &self.prepared;
        let source_match = |p: &Pick| {
            if !commands {
                return None;
            }
            if !p.source_label.is_empty() {
                return (p.source_label != p.label).then(|| query.score(&p.source_label)).flatten();
            }
            crate::keymap::Action::from_id(&p.value).map(|a| a.source_label()).filter(|label| *label != p.label)
                .and_then(|label| query.score(&label))
        };
        let extra = |p: &Pick| (profiles || matches!(self.kind, OverlayKind::CommandHistory(_)))
            .then(|| query.score(&p.hint).or_else(|| query.score(&p.group)))
            .flatten()
            .map(|score| score - 20);
        if self.query.trim().is_empty() {
            self.shown.clear();
            self.shown.extend((0..self.items.len()).map(|i| (i, Vec::new())));
        } else {
            let mut previous = None;
            let mut count = 0;
            self.scores.resize(self.items.len(), 0);
            for (i, p) in self.items.iter().enumerate() {
                if p.action == PickAction::Profile(crate::picker::Role::Clear) { continue; }
                let mut ranges = Vec::new();
                let score = if let Some(text) = &p.collected {
                    let score = match previous {
                        Some((old, score)) if std::sync::Arc::ptr_eq(old, text) => score,
                        _ => query.score(text),
                    };
                    previous = Some((text, score));
                    score
                } else {
                    let label = if self.score_only {
                        query.score(&p.label)
                    } else {
                        query.highlight(&p.label, || self.shown.get_mut(count).map(|row| std::mem::take(&mut row.1)).unwrap_or_default())
                            .map(|m| { ranges = m.ranges; m.score })
                    };
                    label.or_else(|| source_match(p)).or_else(|| extra(p))
                };
                let Some(score) = score else { continue };
                self.scores[i] = score;
                if count < self.shown.len() { self.shown[count] = (i, ranges); }
                else { self.shown.push((i, ranges)); }
                count += 1;
            }
            self.shown.truncate(count);
            let items = &self.items;
            let scores = &self.scores;
            self.shown.sort_unstable_by(|a, b| items[a.0].rank.cmp(&items[b.0].rank).then(scores[b.0].cmp(&scores[a.0])).then(a.0.cmp(&b.0)));
        }
        if matches!(self.kind, OverlayKind::TerminalImport(_)) && self.terminal_import.is_none() {
            let path = self.query.trim();
            if std::path::Path::new(path).is_absolute() {
                self.shown.insert(0, (self.items.len(), Vec::new()));
                self.items.push(Pick { label: path.into(), value: format!("open:{path}"), ..Default::default() });
            }
        }
        if (self.kind == OverlayKind::ImportSchemes || self.terminal_import.is_some()) && !self.items.is_empty() {
            self.shown.retain(|(i, _)| *i != 0);
            self.shown.insert(0, (0, Vec::new()));
        }
        if profiles && self.kind != OverlayKind::TabProfiles {
            if let Some((target, explicit)) = QuickTarget::parse(&self.query, self.quick_provider, self.quick_ssh).filter(|(target, _)| self.profile_section.is_none_or(|s| s.matches_quick(target))) {
                self.items.push(quick_pick(tf("Connect to {target}", &[("target", &target.label())]), target.provider_label(), format!("{QUICK}{}", target.value())));
                let at = if explicit { 0 } else { self.shown.len() };
                self.shown.insert(at, (self.items.len() - 1, Vec::new()));
            }
        }
        if self.offers_settings && !self.query.trim().is_empty() {
            const SHOWN_CHARS: usize = 120;
            let query = self.query.trim();
            let shown = query.char_indices().nth(SHOWN_CHARS).map_or_else(|| query.to_owned(), |(end, _)| format!("{}…", &query[..end]));
            self.shown.push((self.items.len(), Vec::new()));
            self.items.push(Pick { action: PickAction::SearchSettings, label: tf("Search settings for “{query}”", &[("query", &shown)]), value: query.to_owned(), ..Pick::default() });
        }
        self.selected = 0;
        self.scroll = 0;
    }

    fn filter_serial_speeds(&mut self) {
        self.shown.clear();
        self.selected = 0;
        self.scroll = 0;
        let query = self.query.trim();
        if query.is_empty() {
            self.shown.extend((0..self.items.len()).map(|i| (i, Vec::new())));
            self.selected = self.items.iter().position(|p| p.value == "115200").unwrap_or(0);
        } else if query.bytes().all(|b| b.is_ascii_digit()) {
            let Ok(baud @ 50..=4_000_000) = query.parse::<u32>() else { return };
            self.shown.push((self.items.len(), Vec::new()));
            self.items.push(speed_pick(baud));
        }
    }

    pub(crate) fn accepts_input(&self) -> bool {
        !matches!(self.kind, OverlayKind::CrashRecovery | OverlayKind::CrashReport | OverlayKind::OpenGroup | OverlayKind::KillSession | OverlayKind::SessionActions | OverlayKind::MacroConfirm | OverlayKind::TransferCollision(_) | OverlayKind::DeleteSnippet)
    }

    pub fn insert(&mut self, text: &str) {
        self.insert_at(self.query.len()..self.query.len(), text);
    }

    pub(crate) fn insert_at(&mut self, range: Range<usize>, text: &str) -> usize {
        if !self.accepts_input() { return range.start; }
        let limit = if self.kind.searches_output() || matches!(self.kind, OverlayKind::FindFile(_)) {
            Some(crate::search_sessions::MAX_QUERY_CHARS)
        } else if matches!(self.kind, OverlayKind::WorkspaceName { .. }) {
            Some(crate::workspaces::MAX_NAME_CHARS)
        } else if matches!(self.kind, OverlayKind::SnippetName | OverlayKind::Parameters | OverlayKind::RenameSnippet) {
            Some(usize::MAX)
        } else if matches!(self.kind, OverlayKind::SnapshotName | OverlayKind::AllWindowsSnapshotName) {
            Some(crate::snapshots::MAX_NAME_CHARS)
        } else {
            None
        };
        let start = range.start;
        self.query.replace_range(range, "");
        let filtered;
        let insert = if let Some(limit) = limit {
            let left = limit.saturating_sub(self.query.chars().count());
            filtered = text.chars().filter(|c| !c.is_control()).take(left).collect::<String>();
            &filtered
        } else { text };
        self.query.insert_str(start, insert);
        self.refilter();
        start + insert.len()
    }

    pub fn backspace(&mut self, word: bool) {
        if word {
            crate::text_editor::delete_last_word(&mut self.query);
        } else {
            self.query.pop();
        }
        self.refilter();
    }

    pub fn step(&mut self, delta: isize) {
        if self.shown.is_empty() {
            return;
        }
        self.selected = self.selection_after(delta);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + VISIBLE {
            self.scroll = self.selected + 1 - VISIBLE;
        }
    }

    pub(crate) fn selection_after(&self, delta: isize) -> usize {
        let n = self.shown.len() as isize;
        if n == 0 { return 0; }
        let next = (self.selected as isize).saturating_add(delta);
        if delta == -1 || delta == 1 { next.rem_euclid(n) as usize } else { next.clamp(0, n - 1) as usize }
    }

    pub fn select(&mut self, index: usize) {
        if index < self.shown.len() {
            self.selected = index;
            self.scroll = index.saturating_sub(VISIBLE / 2).min(self.shown.len().saturating_sub(VISIBLE));
            self.scroll_offset = None;
        }
    }

    pub fn selected_value(&self) -> Option<String> {
        self.shown.get(self.selected).map(|(i, _)| self.items[*i].value.clone())
    }

    pub(crate) fn selected_pick(&self) -> Option<&Pick> {
        self.shown.get(self.selected).map(|(i, _)| &self.items[*i])
    }

    pub fn header_before(&self, position: usize) -> Option<&str> {
        let (item, _) = self.shown.get(position)?;
        let group = self.items[*item].group.as_str();
        if group.is_empty() {
            return None;
        }
        let previous = position.checked_sub(1).and_then(|p| self.shown.get(p)).map(|(i, _)| self.items[*i].group.as_str());
        (position == self.scroll || previous != Some(group)).then_some(group)
    }

    pub fn query_text(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, text: &str) {
        text.clone_into(&mut self.query);
        self.refilter();
    }

    pub(crate) fn refresh_filter(&mut self) {
        self.refilter();
    }

    pub(crate) fn on_fallback_row(&self) -> bool {
        self.selected == 0 && self.selected_pick().is_some_and(|pick| pick.action == PickAction::SearchSettings)
    }

    pub(crate) fn replace_commands(&mut self, section: CommandSection, rows: Vec<Pick>) -> bool {
        let fallback = self.on_fallback_row();
        let extra = self.items.split_off(self.base.min(self.items.len()));
        let start = self.items.partition_point(|p| p.section < section);
        let end = self.items.partition_point(|p| p.section <= section);
        if self.items[start..end] == rows {
            self.items.extend(extra);
            return false;
        }
        let selected = self.shown.get(self.selected).filter(|_| !fallback).and_then(|&(index, _)| {
            if index < start { return Some(index); }
            if index >= end { return Some(index - (end - start) + rows.len()); }
            let old = &self.items[index];
            rows.iter().position(|p| p.action == old.action && p.value == old.value).map(|i| start + i)
        });
        self.items.splice(start..end, rows);
        self.base = self.items.len();
        self.refilter();
        if let Some(at) = self.shown.iter().position(|&(i, _)| Some(i) == selected) { self.select(at); }
        true
    }

    pub(crate) fn replace_results(&mut self, mut items: Vec<Pick>) {
        items.retain(|pick| pick.action != PickAction::SearchSettings);
        self.base = items.len();
        self.items = items;
        self.refilter();
    }
}

#[cfg(test)]
#[path = "../test/overlay.rs"]
mod tests;
