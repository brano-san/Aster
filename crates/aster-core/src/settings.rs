use crate::vault_settings::{DialogKind, VaultDialog};
use crate::app::{App, Effect};
use crate::config::Config;
use crate::i18n::{t, tf};
use crate::keymap::{format_binding, Action};
use crate::profiles_page::{self, GroupEditor, Header, TreeKind, TreeRow};
use crate::profiles_page::editor::ProfileEditor;
use crate::settings_colors::SchemeTab;
use crate::config_notice::ConfigStatus;
use crate::settings_search::{fold_query, found, item_matches, match_rank, shortcut_rank};
use std::collections::BTreeSet;
use crate::shortcut_capture::Capture;
use toml::Value;

mod catalog;
mod values;
mod geometry;
mod input;
pub use catalog::{Control, Setting, APPLICATION_ICON, SETTINGS, SHORTCUTS, EXTENSIONS, PROFILES, PAGE_IDS, PAGES, shortcut};
pub(crate) use catalog::{setting_icon, COLORS, SYNC, APPLICATION_ACTIONS, CONFIG_FILE};
use catalog::{Info, Os, VAULT, SYSTEM, shortcut_actions, section_of};
pub use values::{get, set};
pub(crate) use values::{color_value, DisplayValues, ConfigValues};
use values::{format_list, is_font_weight, number_text};
pub use geometry::{RowKind, Row, geometry};
pub(crate) use geometry::{CONTROL_WIDTH, CARD_PAD, CARD_TEXT, CARD_RADIUS, NAME_LINE, HINT_LINE, card_text_width, Measurements, Scrollbar, column_widths, ShortcutLayout};
use geometry::{SettingsGeometry, RowLayout, page_geometry};
pub(crate) use input::shortcut_edit_key;

#[cfg(test)]
std::thread_local!(pub(crate) static LIST_WORK: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) });

#[cfg(test)]
pub(crate) fn record_list_work(layouts: usize, measurements: usize) {
    LIST_WORK.with(|work| {
        let (rows, texts) = work.get();
        work.set((rows + layouts, texts + measurements));
    });
}

#[derive(Default)]
pub(crate) struct SettingTip {
    target: Option<usize>,
    pub due: Option<std::time::Instant>,
}

impl SettingTip {
    pub fn track(&mut self, hot: Option<usize>, now: std::time::Instant) -> Option<&'static str> {
        let target = hot.filter(|&i| SETTINGS.get(i).is_some_and(|s| s.details.is_some()));
        if self.target != target {
            self.target = target;
            self.due = target.map(|_| now + std::time::Duration::from_millis(1200));
        }
        if self.due.is_some() { return None; }
        SETTINGS[target?].details.map(t)
    }

    pub fn reveal(&mut self, now: std::time::Instant) -> bool {
        self.due.take_if(|due| now >= *due).is_some()
    }
}

#[derive(Clone, PartialEq)]
pub struct RestartSettings(Vec<Option<Value>>);

impl RestartSettings {
    pub fn from_config(config: &Config) -> Self {
        let mut values = ConfigValues::new(config);
        Self(SETTINGS.iter().filter(|s| s.restart).map(|s| values.get(s.key).map(std::borrow::Cow::into_owned)).collect())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileRow {
    pub group: Option<String>,
    pub badge: String,
    pub tint: u32,
    pub id: String,
    pub name: String,
    pub detail: String,
    pub layout: bool,
    pub source: Option<crate::builtin_sources::BuiltinSource>,
    pub default: bool,
    pub hidden: bool,
}

impl ProfileRow {
    pub(crate) fn detail_text(&self) -> &str {
        if self.layout { t("Layout") } else { &self.detail }
    }

    pub(crate) fn shown_detail(&self) -> &str {
        if self.hidden && self.default { t("The + button still opens this profile") } else { self.detail_text() }
    }

    pub(crate) fn tags(&self) -> [(bool, &'static str, bool); 3] {
        [(self.default, t("Default"), true), (self.hidden, t("Hidden"), false), (self.source.is_some(), t("Built in"), false)]
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SchemeRow {
    pub name: String,
    pub custom: bool,
    pub source: Option<String>,
    pub foreground: u32,
    pub background: u32,
    pub colors: [u32; 16],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultIssue {
    Locked, WrongPassphrase, Corrupted, Unsupported, SaveFailed, EmptyPassphrase, AlreadyConfigured, NotConfigured, Unavailable,
    EntryMissing, EmptyLabel, DuplicateLabel, ExportFailed, ImportFailed, ConfigReadFailed,
}

impl VaultIssue {
    pub fn message(self) -> &'static str {
        match self {
            Self::Locked => t("The vault is locked"),
            Self::WrongPassphrase => t("Wrong master passphrase"),
            Self::Corrupted => t("The vault is corrupted"),
            Self::Unsupported => t("Unsupported vault format"),
            Self::SaveFailed => t("Could not save the vault"),
            Self::EmptyPassphrase => t("Enter a master passphrase"),
            Self::AlreadyConfigured => t("The vault is already configured"),
            Self::NotConfigured => t("The vault is not configured"),
            Self::Unavailable => t("The vault is unavailable"),
            Self::EntryMissing => t("The secret no longer exists"),
            Self::EmptyLabel => t("Enter a label for the secret"),
            Self::DuplicateLabel => t("A key file already uses this label"),
            Self::ExportFailed => t("Could not create the export file"),
            Self::ImportFailed => t("Could not read the key file"),
            Self::ConfigReadFailed => t("Could not read the encrypted config"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultEntry {
    pub kind: aster_vault::SecretKind,
    pub key: String,
    pub label: String,
}

impl VaultEntry {
    pub(crate) fn kind_label(&self) -> &'static str {
        use aster_vault::SecretKind;
        match self.kind {
            SecretKind::SshPassword => t("SSH password"),
            SecretKind::KeyPassphrase => t("Key passphrase"),
            SecretKind::KeyFile => t("Key file"),
            SecretKind::Other => t("Other secret"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VaultView {
    pub configured: bool,
    pub unlocked: bool,
    pub entries: Vec<VaultEntry>,
    pub error: Option<VaultIssue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VaultRow {
    Create, Unlock, Manage, Import, Entry(usize),
}

impl VaultRow {
    fn text(self) -> (&'static str, &'static str) {
        match self {
            Self::Create => ("Set a master passphrase", "Encrypt new passwords in the config instead of using the system credential store"),
            Self::Unlock => ("Show vault contents", "The vault is locked"),
            Self::Manage => ("Manage vault", ""),
            Self::Import => ("Import key file", ""),
            Self::Entry(_) => ("", ""),
        }
    }

    pub(crate) fn labels(self, view: &VaultView) -> (&str, &str) {
        if let Self::Entry(i) = self {
            let entry = &view.entries[i];
            return (&entry.label, entry.kind_label());
        }
        let (label, hint) = self.text();
        (t(label), t(hint))
    }
}

impl VaultView {
    fn row(&self, index: usize) -> Option<VaultRow> {
        if !self.configured {
            return (index == 0).then_some(VaultRow::Create);
        }
        if !self.unlocked {
            return [VaultRow::Unlock, VaultRow::Manage].get(index).copied();
        }
        match index {
            0 => Some(VaultRow::Manage),
            1 => Some(VaultRow::Import),
            _ => self.entries.get(index - 2).map(|_| VaultRow::Entry(index - 2)),
        }
    }
}

pub(crate) use crate::setting_edit::InlineEdit;

pub fn split_args(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in text.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                    any = false;
                }
            }
            (None, c) => current.push(c),
        }
    }
    if any || !current.is_empty() {
        out.push(current);
    }
    out
}

pub fn join_args(args: &[String]) -> String {
    args.iter().map(|arg| {
        if !arg.is_empty() && !arg.contains(['"', '\'']) && !arg.contains(char::is_whitespace) {
            arg.clone()
        } else if arg.contains('"') && !arg.contains('\'') {
            format!("'{arg}'")
        } else {
            format!("\"{}\"", arg.replace('"', "\"'\"'\""))
        }
    }).collect::<Vec<_>>().join(" ")
}

pub(crate) fn profile_base(slug: &str, mut occupied: impl FnMut(&str) -> bool) -> String {
    let base = format!("custom:{slug}");
    if !occupied(&base) { return base; }
    (2..).map(|n| format!("{base}-{n}")).find(|id| !occupied(id)).unwrap_or(base)
}

pub(crate) fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_alphanumeric() {
            s.push(c);
        } else if !s.ends_with('-') {
            s.push('-');
        }
    }
    let s = s.trim_matches('-').to_owned();
    if s.is_empty() {
        "profile".into()
    } else {
        s
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsPage {
    pub(crate) measured: Option<Measurements>,
    row_layout: std::cell::RefCell<Option<RowLayout>>,
    os: Os,
    tray_supported: Option<bool>,
    pub(crate) shortcut_keys: std::collections::HashMap<Action, Vec<String>>,
    pub query: String,
    pub shown: Vec<usize>,
    pub selected: usize,
    pub scroll: f32,
    pub(crate) font_matches: Vec<String>,
    pub(crate) font_index: usize,
    pub(crate) font_replace: bool,
    pub(crate) choice_menu: Option<ChoiceMenu>,
    pub(crate) editing: Option<InlineEdit>,
    pub(crate) capture: Option<Capture>,
    pub(crate) profile_actions: Vec<crate::picker::ProfileAction>,
    pub(crate) shortcut_rows: std::collections::BTreeMap<usize, ShortcutLayout>,
    pub(crate) info_rows: std::collections::BTreeMap<usize, Vec<String>>,
    pub(crate) hint_rows: std::collections::BTreeMap<usize, Vec<String>>,
    pub(crate) name_rows: std::collections::BTreeMap<usize, Vec<String>>,
    pub(crate) focus_visible: bool,
    pub notice: Option<String>,
    pub profiles: Vec<ProfileRow>,
    pub(crate) vault: VaultView,
    pub(crate) sync: crate::sync_settings::Page,
    launcher_installed: Option<bool>,
    default_terminal: crate::default_terminal::State,
    installation: crate::installation::State,
    pub(crate) vault_dialog: Option<VaultDialog>,
    vault_input_interrupted: bool,
    pub schemes: Vec<SchemeRow>,
    pub(crate) scheme_tab: SchemeTab,
    pub(crate) effective_scheme: String,
    pub(crate) deleting_scheme: Option<String>,
    pub(crate) scheme_editor: Option<crate::scheme_editor::SchemeEditor>,
    pub(crate) editor: Option<ProfileEditor>,
    pub(crate) group_editor: Option<GroupEditor>,
    pub(crate) defaults_kind: Option<crate::profile::ProfileKind>,
    pub(crate) groups: Vec<crate::profile::ProfileGroup>,
    pub(crate) collapsed: BTreeSet<Header>,
    tree: Vec<TreeRow>,
    pub deleting: Option<String>,
    pub page: usize,
    pub(crate) profiles_advanced: bool,
    pub(crate) show_hidden_profiles: bool,
    pub(crate) extensions: crate::extensions_page::Page,
    pub(crate) restart_pending: bool,
    pub(crate) row_shift: Option<RowShift>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowShift {
    pub offsets: std::collections::HashMap<String, f32>,
    pub since: std::time::Instant,
}

impl RowShift {
    pub(crate) fn offset(&self, key: &str, now: std::time::Instant) -> f32 {
        let left = 1.0 - crate::motion::eased(self.since, now, crate::motion::SLIDE);
        self.offsets.get(key).map_or(0.0, |offset| offset * left)
    }

    pub(crate) fn done(&self, now: std::time::Instant) -> bool {
        now.saturating_duration_since(self.since) >= crate::motion::SLIDE
    }
}

#[derive(Clone, Debug, PartialEq)]
struct NumberOptions {
    min: f64,
    max: f64,
    step: f64,
    steps: usize,
    integer: bool,
    percent: bool,
}

impl NumberOptions {
    fn number(&self, index: usize) -> f64 {
        ((self.min + index as f64 * self.step).min(self.max) * 1000.0).round() / 1000.0
    }
}

impl ChoiceMenu {
    pub(crate) fn len(&self) -> usize {
        self.numbers.as_ref().map_or(self.options.len(), |range| range.steps + 1)
    }

    pub(crate) fn label(&self, index: usize) -> std::borrow::Cow<'_, str> {
        let Some(range) = &self.numbers else { return self.options[index].1.as_str().into() };
        let n = range.number(index);
        if range.percent { format!("{:.0}%", n * 100.0).into() } else { number_text(n).into() }
    }

    fn value(self, index: usize) -> Option<Value> {
        if let Some(range) = self.numbers {
            if index > range.steps { return None; }
            let n = range.number(index);
            return Some(if range.integer { Value::Integer(n.round() as i64) } else { Value::Float(n) });
        }
        self.options.into_iter().nth(index).map(|o| o.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ChoiceMenu {
    pub options: Vec<(Value, String)>,
    numbers: Option<NumberOptions>,
    pub index: usize,
    first: usize,
}

impl SettingsPage {
    pub(crate) fn application_page(&self) -> bool {
        PAGES.get(self.page) == Some(&SYSTEM) && !self.searching()
    }

    pub(crate) fn colors_page(&self) -> bool {
        PAGES[self.page.min(PAGES.len() - 1)] == COLORS
    }

    pub fn new() -> Self {
        let mut page = Self::default();
        page.refilter();
        page
    }

    fn keys_of(&self, action: &Action) -> &[String] {
        self.shortcut_keys.get(action).map_or(&[], Vec::as_slice)
    }

    fn result_rank(&self, item: usize, query: &str) -> Option<(u8, usize)> {
        let rank = if let Some(setting) = SETTINGS.get(item) {
            match_rank(query, &[setting.label, t(setting.label)], &[setting.hint, t(setting.hint)], setting.key)
        } else if item < self.profile_base() {
            let rank = if let Some(entry) = self.profile_action(item) {
                shortcut_rank(&entry.action, entry.name.as_deref(), self.keys_of(&entry.action), query)?
            } else {
                let action = &shortcut_actions()[item - SETTINGS.len()];
                shortcut_rank(action, None, self.keys_of(action), query)?
            };
            return Some((rank, PAGES.iter().position(|page| *page == SHORTCUTS).unwrap()));
        } else if let Some(profile) = self.profile_at(item) {
            match_rank(query, &[&profile.name], &[&profile.detail], &profile.id)
        } else if let Some(scheme) = self.scheme_at(item) {
            match_rank(query, &[&scheme.name], &[], "")
        } else if let Some(row) = self.vault_at(item) {
            let (label, hint) = row.labels(&self.vault);
            match_rank(query, &[label], &[hint], "")
        } else if let Some(row) = self.sync_row(item) {
            let (label, hint) = self.sync.labels(row);
            match_rank(query, &[&label], &[&hint], "")
        } else { 5 };
        Some((rank, PAGES.iter().position(|page| *page == self.section(item)).unwrap_or(PAGES.len())))
    }

    pub(crate) fn refilter(&mut self) {
        self.invalidate_measurements();
        self.choice_menu = None;
        let colors_page = self.colors_page();
        let folded = fold_query(&self.query);
        let query = if colors_page { "" } else { folded.as_str() };
        let page = PAGES[self.page.min(PAGES.len() - 1)];
        let global = self.searching() && !self.searching_vault();
        let include = |section: &str| global || page == section;
        self.tree = if include(PROFILES) {
            profiles_page::filtered_tree(&self.groups, &self.profiles, &self.collapsed, query, self.show_hidden_profiles)
        } else {
            Vec::new()
        };
        let base = self.profile_base();
        let mut shown: Vec<_> = (0..SETTINGS.len()).filter(|&i| {
            if !include(SETTINGS[i].section) || !SETTINGS[i].supported(self.os, self.tray_supported.unwrap_or(self.os == Os::Windows)) { return false; }
            let available = match SETTINGS[i].control {
                Control::Run { action: Action::ApplicationsMenu(install), .. } => self.launcher_installed == Some(!install),
                Control::Run { action: Action::InstallForUser, .. } => self.installation == crate::installation::State::Available,
                Control::Run { action: Action::DefaultTerminal(enable), .. } => self.default_terminal.offers(*enable),
                _ if SETTINGS[i].section == SYNC => self.sync.setting_visible(SETTINGS[i].key),
                _ => true,
            };
            available && (self.vault.configured || SETTINGS[i].key != "vault.encrypt-config") && (!colors_page || self.query.trim().is_empty() && !SchemeTab::matches_setting(SETTINGS[i].key)) && (query.is_empty() || item_matches(i, query))
        }).collect();
        let vault_rows = (0..).take_while(|_| include(VAULT)).map_while(|k| self.vault.row(k).map(|row| (k, row))).filter_map(|(k, row)| {
            if query.is_empty() { return Some(self.vault_base() + k); }
            let (source, hint) = row.text();
            let (label, detail) = row.labels(&self.vault);
            found(&format!("{VAULT} {} {source} {hint} {label} {detail}", t(VAULT)), query).then_some(self.vault_base() + k)
        });
        let before_vault = shown.iter().position(|&i| SETTINGS[i].section == VAULT).unwrap_or(shown.len());
        shown.splice(before_vault..before_vault, vault_rows);
        let sync_rows = (0..).take_while(|_| include(SYNC)).map_while(|i| self.sync.row(i).map(|row| (i, row))).filter_map(|(i, row)| {
            if query.is_empty() { return Some(self.sync_base() + i); }
            let (label, detail) = self.sync.labels(row);
            found(&format!("{SYNC} {} {label} {detail}", t(SYNC)), query).then_some(self.sync_base() + i)
        });
        let after_sync = shown.iter().rposition(|&i| SETTINGS.get(i).is_some_and(|s| s.section == SYNC)).map_or(shown.len(), |i| i + 1);
        shown.splice(after_sync..after_sync, sync_rows);
        let shortcuts = (SETTINGS.len()..base).take_while(|_| include(SHORTCUTS));
        let scheme_base = self.scheme_base();
        let schemes = self.schemes.iter().enumerate().take_while(|_| include(COLORS)).filter(|(_, row)| {
            folded.is_empty() || found(&row.name, &folded)
        }).map(|(k, _)| scheme_base + k);
        let after_colors = shown.iter().rposition(|&i| SETTINGS.get(i).is_some_and(|s| s.section == COLORS)).map_or(shown.len(), |n| n + 1);
        shown.splice(after_colors..after_colors, schemes);
        if colors_page && !self.query.is_empty() {
            if let Some(item) = self.scheme_item(&self.effective_scheme).filter(|i| !shown.contains(i)) {
                shown.push(item);
            }
        }
        shown.extend((base..base + self.tree.len()).chain(shortcuts));
        self.deleting = None;
        self.shown = if self.extensions_page() {
            Vec::new()
        } else if self.searching_vault() && !self.query.trim().is_empty() {
            shown.into_iter().filter(|i| matches!(self.vault_at(*i), Some(VaultRow::Entry(_)))).collect()
        } else if colors_page || self.query.trim().is_empty() {
            shown.into_iter().filter(|&i| {
                if self.profile_action(i).is_some() { return page == SHORTCUTS; }
                if self.section(i) != page { return false; }
                if page != PROFILES { return true; }
                if let Some(row) = self.tree_at(i) {
                    !matches!(row.kind, TreeKind::NewGroup) && (matches!(row.kind, TreeKind::DefaultsHeader | TreeKind::Defaults(_)) == self.profiles_advanced)
                } else {
                    (SETTINGS[i].key != "terminal.profile") == self.profiles_advanced
                }
            }).collect()
        } else {
            shown
        };
        if self.searching() {
            let mut ranked: Vec<_> = self.shown.iter().filter_map(|&item| self.result_rank(item, query).map(|rank| (rank, item))).collect();
            ranked.sort_by_key(|&(rank, _)| rank);
            self.shown.clear();
            self.shown.extend(ranked.into_iter().map(|(_, item)| item));
        }
        if self.application_page() {
            self.shown.sort_by_key(|&i| APPLICATION_ACTIONS.iter().position(|&key| SETTINGS[i].key == key).unwrap_or(APPLICATION_ACTIONS.len()));
        }
        self.deleting_scheme = None;
        if self.restore_edit() { return; }
        self.selected = 0;
        self.scroll = 0.0;
    }

    pub fn searching(&self) -> bool {
        !self.colors_page() && !self.extensions_page() && !self.query.trim().is_empty()
    }

    pub(crate) fn show_page(&mut self, page: usize) {
        self.page = page.min(PAGES.len() - 1);
        self.query.clear();
        self.font_matches.clear();
        self.font_replace = false;
        self.capture = None;
        self.editing = None;
        self.cancel_vault_input();
        self.notice = None;
        self.refilter();
    }

    pub fn current(&self) -> Option<&'static Setting> {
        self.shown.get(self.selected).and_then(|&i| SETTINGS.get(i))
    }

    pub fn current_shortcut(&self) -> Option<Action> {
        self.shown.get(self.selected).and_then(|&i| self.shortcut(i))
    }

    fn profile_action(&self, item: usize) -> Option<&crate::picker::ProfileAction> {
        self.profile_actions.get(item.checked_sub(SETTINGS.len() + shortcut_actions().len())?)
    }

    pub(crate) fn shortcut(&self, item: usize) -> Option<Action> {
        shortcut(item).or_else(|| self.profile_action(item).map(|entry| entry.action.clone()))
    }

    pub(crate) fn shortcut_name(&self, item: usize) -> Option<&str> {
        self.profile_action(item)?.name.as_deref()
    }

    fn profile_base(&self) -> usize {
        SETTINGS.len() + shortcut_actions().len() + self.profile_actions.len()
    }

    pub fn profile_at(&self, item: usize) -> Option<&ProfileRow> {
        match self.tree_at(item)?.kind {
            TreeKind::Profile(k) => self.profiles.get(k),
            _ => None,
        }
    }

    pub(crate) fn tree_at(&self, item: usize) -> Option<&TreeRow> {
        self.tree.get(item.checked_sub(self.profile_base())?)
    }

    pub(crate) fn row_key(&self, item: usize) -> String {
        match self.tree_at(item).map(|row| &row.kind) {
            Some(TreeKind::Profile(k)) => format!("profile {}", self.profiles[*k].id),
            Some(kind) => format!("tree {kind:?}"),
            None if item >= self.scheme_base() => format!("after {}", item - self.scheme_base()),
            None => format!("item {item}"),
        }
    }

    pub fn is_new_profile(&self, item: usize) -> bool {
        self.tree_at(item).is_some_and(|r| r.kind == TreeKind::NewProfile)
    }

    fn scheme_base(&self) -> usize {
        self.profile_base() + self.tree.len()
    }

    pub fn scheme_at(&self, item: usize) -> Option<&SchemeRow> {
        item.checked_sub(self.scheme_base()).and_then(|k| self.schemes.get(k))
    }

    pub(crate) fn scheme_item(&self, name: &str) -> Option<usize> {
        self.schemes.iter().position(|s| s.name.eq_ignore_ascii_case(name)).map(|k| self.scheme_base() + k)
    }

    fn vault_base(&self) -> usize {
        self.scheme_base() + self.schemes.len()
    }

    pub(crate) fn vault_at(&self, item: usize) -> Option<VaultRow> {
        self.vault.row(item.checked_sub(self.vault_base())?)
    }

    fn sync_base(&self) -> usize {
        self.vault_base() + self.vault.entries.len() + 2
    }

    pub(crate) fn sync_row(&self, item: usize) -> Option<crate::sync_settings::Row> {
        self.sync.row(item.checked_sub(self.sync_base())?)
    }

    pub(crate) fn editing(&self) -> bool {
        self.editing.is_some() || self.editing_passphrase()
    }

    pub(crate) fn editing_passphrase(&self) -> bool {
        self.vault_dialog.is_some() || self.vault_input_interrupted
    }

    pub(crate) fn edit_text(&self) -> &str {
        self.editing.as_ref().map(InlineEdit::text).unwrap_or_default()
    }

    pub(crate) fn cancel_vault_input(&mut self) {
        self.vault_dialog = None;
        self.vault_input_interrupted = false;
    }

    pub(crate) fn page_title(&self) -> &'static str {
        if self.searching() { t("Settings") } else { t(PAGES[self.page]) }
    }

    pub(crate) fn search_prompt(&self) -> Option<&'static str> {
        if self.extensions_page() { return self.extensions.available.then(|| t("Search extensions")); }
        Some(if self.colors_page() { t("Search color schemes") } else if self.searching_vault() { t("Search secrets") } else { t("Search settings") })
    }

    pub(crate) fn searching_vault(&self) -> bool {
        PAGES[self.page] == VAULT && self.vault.unlocked
    }

    pub(crate) fn vault_notice(&self) -> Option<&str> {
        if self.vault_input_interrupted {
            return Some(t("Vault state changed. Press Esc to leave this field."));
        }
        self.notice.as_deref().or_else(|| self.vault.error.map(VaultIssue::message))
    }

    pub fn section(&self, item: usize) -> &'static str {
        if self.sync_row(item).is_some() {
            SYNC
        } else if self.vault_at(item).is_some() {
            VAULT
        } else if self.scheme_at(item).is_some() {
            COLORS
        } else if let Some(entry) = self.profile_action(item) {
            if crate::settings_search::profile_shortcut(&entry.action) { PROFILES } else { SHORTCUTS }
        } else if self.tree_at(item).is_some() {
            PROFILES
        } else {
            section_of(item)
        }
    }

    pub fn current_item(&self) -> Option<usize> {
        self.shown.get(self.selected).copied()
    }

    fn step(&mut self, delta: isize) {
        if self.shown.is_empty() && !self.restart_pending {
            return;
        }
        let last = self.shown.len() as isize - 1 + isize::from(self.restart_pending);
        self.selected = (self.selected as isize + delta).clamp(0, last) as usize;
        if self.current_item().and_then(|i| self.tree_at(i)).is_some_and(|r| r.kind == TreeKind::DefaultsHeader) {
            self.selected = (self.selected as isize + delta.signum()).clamp(0, last) as usize;
        }
    }
}

impl App {
    pub fn vault_state(&mut self, view: VaultView) {
        if self.vault == view {
            return;
        }
        self.refresh_prompt_secrets(&view);
        for page in self.settings.iter_mut().chain(&mut self.settings_stash) {
            let current = page.current_item();
            let old_row = current.and_then(|item| page.vault_at(item));
            let old_entry = match old_row {
                Some(VaultRow::Entry(i)) => Some(page.vault.entries[i].clone()),
                _ => None,
            };
            let scroll = page.scroll;
            if page.vault.unlocked && !view.unlocked {
                let interrupted = page.vault_dialog.as_ref().is_some_and(|dialog| dialog.kind.sensitive() && !dialog.waiting);
                page.cancel_vault_input();
                page.vault_input_interrupted = interrupted;
                if PAGES[page.page] == VAULT {
                    page.query.clear();
                }
            }
            if old_row.is_some() {
                page.notice = None;
            }
            page.vault = view.clone();
            page.refilter();
            let at = page.shown.iter().position(|&item| match old_row {
                Some(VaultRow::Entry(_)) => matches!(page.vault_at(item), Some(VaultRow::Entry(k)) if old_entry.as_ref().is_some_and(|old| page.vault.entries[k].key == old.key && page.vault.entries[k].kind == old.kind)),
                Some(row) => page.vault_at(item) == Some(row),
                None => Some(item) == current,
            });
            if let Some(n) = at {
                page.selected = n;
                page.scroll = scroll;
            }
        }
        self.vault = view;
        if self.overlay.as_ref().is_some_and(|o| matches!(o.kind, crate::overlay::OverlayKind::TypeSecret(_))) {
            if self.vault.unlocked {
                let picks = self.secret_picks();
                if let Some(overlay) = &mut self.overlay { overlay.replace_results(picks); }
            } else {
                self.overlay = None;
                self.type_secret_request = None;
            }
        }
        self.reveal_selected();
        self.dirty = true;
    }

    #[cfg(test)]
    pub(crate) fn settings_open(&self) -> bool {
        self.settings.is_some()
    }

    pub(crate) fn open_profile_settings(&mut self) {
        self.show_profile_settings(None);
    }

    pub(crate) fn select_profile_settings(&mut self, id: &str) {
        self.show_profile_settings(Some(id));
    }

    fn show_profile_settings(&mut self, select: Option<&str>) {
        self.open_settings();
        if !self.finish_inline_edit() { return; }
        let profiles = self.profile_rows();
        if let Some(page) = self.settings.as_mut() {
            page.profiles = profiles;
            if let Some(id) = select {
                if page.profiles.iter().any(|p| p.id == id && p.hidden && !p.default) { page.show_hidden_profiles = true; }
                profiles_page::reveal_profile(id, &page.groups, &page.profiles, &mut page.collapsed);
                self.profile_collapsed.clone_from(&page.collapsed);
            }
            page.editor = None;
            page.group_editor = None;
            page.defaults_kind = None;
            page.capture = None;
            page.deleting = None;
            page.profiles_advanced = false;
            page.show_page(PAGES.iter().position(|p| *p == PROFILES).unwrap_or(0));
            if let Some(at) = page.shown.iter().position(|&i| match select {
                Some(id) => page.profile_at(i).is_some_and(|p| p.id == id),
                None => page.profile_at(i).is_some() || page.is_new_profile(i),
            }) {
                page.selected = at;
            }
        }
        self.reveal_selected();
        self.dirty = true;
    }

    pub(crate) fn fresh_settings_page(&self) -> SettingsPage {
        let mut page = SettingsPage { profiles: self.profile_rows(), profile_actions: self.dynamic_actions(), groups: self.config.groups.clone(), collapsed: self.profile_collapsed.clone(), schemes: self.scheme_rows(), vault: self.vault.clone(), launcher_installed: self.launcher_installed, default_terminal: self.default_terminal, installation: self.installation, restart_pending: self.restart_pending(), ..SettingsPage::default() };
        page.tray_supported = Some(self.tray_supported);
        page.shortcut_keys = self.keymap.texts();
        page.sync = crate::sync_settings::Page { backend: self.config.sync.backend, ready: self.config.sync.ready(), entries: self.sync_view.entries.clone(), ..Default::default() };
        page.refilter();
        page
    }

    pub(crate) fn show_settings_page(&mut self, k: usize) {
        if !self.finish_inline_edit() { return; }
        let tab = self.active_scheme_tab();
        self.config_editor.focus = None;
        self.config_editor.selected = None;
        self.config_editor.cancel_paste();
        let Some(page) = self.settings.as_mut() else { return };
        self.list_motion.settings = Default::default();
        page.show_page(k);
        page.sync.delete = None;
        if page.colors_page() {
            self.select_scheme_tab(tab);
        }
        self.visit_extensions_page();
        self.reveal_selected();
        self.refresh_sync_page();
    }

    fn toggle_hidden_profile_filter(&mut self) {
        self.commit_edit();
        if let Some(page) = &mut self.settings {
            page.show_hidden_profiles = !page.show_hidden_profiles;
            page.refilter();
        }
        self.list_motion.settings = Default::default();
        self.dirty = true;
    }

    fn show_profiles_tab(&mut self, advanced: bool) {
        self.commit_edit();
        self.list_motion.settings = Default::default();
        if let Some(page) = self.settings.as_mut() {
            page.profiles_advanced = advanced;
            page.refilter();
        }
        self.dirty = true;
    }

    pub(crate) fn restore_settings_page(&mut self) {
        self.config_editor.load_deferred();
        self.list_motion.settings = Default::default();
        self.settings = Some(self.settings_stash.take().unwrap_or_else(|| self.fresh_settings_page()));
        self.effects.push(Effect::CheckConfigFile);
        self.refresh_sync_page();
    }

    pub fn set_config_path(&mut self, path: Option<String>) {
        self.config_path = path;
        self.dirty = true;
    }

    pub fn set_start_menu_shortcut(&mut self, exists: bool) {
        if self.start_menu_shortcut != exists {
            self.start_menu_shortcut = exists;
            self.dirty = true;
        }
    }

    pub fn set_installation(&mut self, state: crate::installation::State) {
        self.installation = state;
    }

    pub fn installation_error(&mut self, error: &str) {
        self.settings_notice(crate::installation::failed(true, error));
    }

    pub fn start_menu_shortcut_error(&mut self, error: &str) {
        self.settings_notice(tf("Could not update the shortcut: {error}", &[("error", error)]));
    }

    pub fn set_config_encrypted(&mut self, encrypted: bool) {
        self.config_encrypted = encrypted;
        self.dirty = true;
    }

    pub fn set_tray_supported(&mut self, supported: bool) {
        self.tray_supported = supported;
        for page in self.settings.iter_mut().chain(self.settings_stash.iter_mut()) {
            page.tray_supported = Some(supported);
            page.refilter();
        }
    }

    pub fn set_launcher_installed(&mut self, installed: bool) {
        if self.launcher_installed == Some(installed) {
            return;
        }
        self.launcher_installed = Some(installed);
        for page in self.settings.iter_mut().chain(self.settings_stash.iter_mut()) {
            let (selected, scroll) = (page.selected, page.scroll);
            page.launcher_installed = self.launcher_installed;
            page.refilter();
            if page.editing.is_none() { page.selected = selected.min(page.shown.len().saturating_sub(1)); }
            page.scroll = scroll;
        }
        self.reveal_selected();
        self.dirty = true;
    }

    pub fn launcher_error(&mut self, error: &str) {
        self.settings_notice(tf("Could not update the applications menu: {error}", &[("error", error)]));
    }

    pub fn set_default_terminal_state(&mut self, state: crate::default_terminal::State) {
        if self.default_terminal == state {
            return;
        }
        self.default_terminal = state;
        for page in self.settings.iter_mut().chain(self.settings_stash.iter_mut()) {
            let (selected, scroll) = (page.selected, page.scroll);
            page.default_terminal = state;
            page.refilter();
            if page.editing.is_none() { page.selected = selected.min(page.shown.len().saturating_sub(1)); }
            page.scroll = scroll;
        }
        self.reveal_selected();
        self.dirty = true;
    }

    pub fn default_terminal_error(&mut self, error: &str) {
        self.settings_notice(tf("Could not change the default terminal: {error}", &[("error", error)]));
    }

    fn settings_notice(&mut self, message: String) {
        if let Some(page) = self.settings.as_mut() {
            page.notice = Some(message);
        } else {
            self.toast(message, crate::app::TOAST);
        }
        self.dirty = true;
    }

    pub fn global_hotkey_refused(&mut self, key: &str) {
        if key != self.config.appearance.global_hotkey { return; }
        let message = tf("The system refused the global hotkey {key}. Another program may use it.", &[("key", key)]);
        if let Some(page) = self.settings.as_mut() {
            page.notice = Some(message);
        } else if key != crate::config::Config::default().appearance.global_hotkey {
            self.toast(message, std::time::Duration::from_secs(6));
        }
        self.dirty = true;
    }

    pub fn settings_file_error(&mut self, error: &str) {
        self.settings_notice(tf("Could not open the defaults: {error}", &[("error", error)]));
    }

    pub(crate) fn open_settings(&mut self) {
        use crate::app::{Tab, SETTINGS_PANE};
        self.overlay = None;
        match self.tabs.iter().position(|t| t.focus == SETTINGS_PANE) {
            Some(i) => self.active = i,
            None => {
                let at = self.tab_insert_index(false);
                self.tabs.insert(at, Tab::new(crate::panes::Node::Leaf(SETTINGS_PANE), SETTINGS_PANE));
                self.active = at;
            }
        }
        if self.settings.is_none() {
            self.restore_settings_page();
        }
        self.dirty = true;
    }

    fn open_settings_unless_editing(&mut self) -> bool {
        self.open_settings();
        let editing = self.settings.as_ref().is_some_and(|page| page.editor.is_some() || page.group_editor.is_some() || page.scheme_editor.is_some() || page.vault_dialog.is_some());
        if editing { self.toast(t("Save or close the open editor first").into(), crate::app::TOAST); }
        !editing
    }

    pub(crate) fn open_settings_page(&mut self, page: usize) {
        if self.open_settings_unless_editing() { self.show_settings_page(page); }
    }

    pub(crate) fn search_settings(&mut self, query: String) {
        if !self.open_settings_unless_editing() || !self.finish_inline_edit() { return; }
        if self.settings.as_ref().is_some_and(|page| page.colors_page() || page.extensions_page() || PAGES[page.page] == VAULT) { self.show_settings_page(0); }
        if let Some(page) = self.settings.as_mut() {
            page.query = query;
            page.selected = 0;
            page.scroll = 0.0;
            page.refilter();
        }
        self.reveal_selected();
        self.dirty = true;
    }

    pub(crate) fn custom_profile_id(&self, name: &str) -> String {
        profile_base(&slug(name), |id| self.profiles.iter().any(|p| p.id == id))
    }

    pub(crate) fn close_settings(&mut self) {
        self.config_editor.cancel_paste();
        if !self.finish_inline_edit() { return; }
        self.settings = None;
        self.settings_stash = None;
        if let Some(i) = self.tabs.iter().position(|t| t.focus == crate::app::SETTINGS_PANE) {
            self.remove_tab(i);
        }
        self.dirty = true;
    }

    pub fn settings_geometry(&self) -> Option<SettingsGeometry> {
        self.settings.as_ref().map(|p| geometry(self.chrome.content, self.ui(), p))
    }

    fn settings_target(&self) -> Option<SettingsGeometry> {
        let page = self.settings.as_ref()?;
        Some(page_geometry(self.chrome.content, self.ui(), page, Some(page.scroll)))
    }

    pub(crate) fn presented_settings(&self) -> Option<SettingsGeometry> {
        let page = self.settings.as_ref()?;
        let Some((visible, max, at)) = self.list_motion.settings.last_frame(page.scroll) else { return self.settings_target() };
        let mut geo = page_geometry(self.chrome.content, self.ui(), page, Some(visible));
        if max != (geo.height - geo.list.h).max(0.0) { return self.settings_target(); }
        geo.present_rows(page, visible, at, self.animations());
        Some(geo)
    }

    pub(crate) fn settings_viewport(&self, now: std::time::Instant) -> Option<SettingsGeometry> {
        let page = self.settings.as_ref()?;
        let visible = self.list_motion.settings.visible(page.scroll, now);
        Some(page_geometry(self.chrome.content, self.ui(), page, Some(visible)))
    }

    pub(crate) fn settings_row_tops(&self) -> Vec<(String, f32)> {
        let Some(page) = self.settings.as_ref() else { return Vec::new() };
        let geo = page_geometry(self.chrome.content, self.ui(), page, None);
        geo.rows.iter().filter_map(|row| match row.kind {
            RowKind::Item(n) => page.shown.get(n).map(|&item| (page.row_key(item), row.rect.y)),
            RowKind::Section(_) => None,
        }).collect()
    }

    pub(crate) fn slide_settings_rows(&mut self, before: Vec<(String, f32)>) {
        let animate = self.animations();
        let now = self.clock();
        let after = self.settings_row_tops();
        let Some(page) = self.settings.as_mut() else { return };
        let before: std::collections::HashMap<_, _> = before.into_iter().collect();
        let offsets: std::collections::HashMap<_, _> = after.into_iter().filter_map(|(key, y)| {
            let offset = before.get(&key)? - y;
            (offset.abs() > 0.5).then_some((key, offset))
        }).collect();
        page.row_shift = (animate && !offsets.is_empty()).then_some(RowShift { offsets, since: now });
        self.dirty = true;
    }

    pub fn setting_options(&self, control: Control) -> Vec<(String, String)> {
        match control {
            Control::Choice(list) => list.iter().map(|(v, l)| ((*v).to_owned(), t(l).to_owned())).collect(),
            Control::Schemes => self.scheme_names().into_iter().map(|n| (n.clone(), n)).collect(),
            Control::Profiles => {
                let fallback;
                let rows = if let Some(page) = &self.settings { &page.profiles } else { fallback = self.profile_rows(); &fallback };
                std::iter::once((String::new(), t("First available").into())).chain(rows.iter().filter(|p| !p.hidden).map(|p| (p.id.clone(), p.name.clone()))).collect()
            }
            _ => Vec::new(),
        }
    }

    pub fn setting_text(&self, setting: &Setting) -> String {
        self.setting_text_from(setting, &mut ConfigValues::new(&self.config))
    }

    pub(crate) fn setting_text_from(&self, setting: &Setting, values: &mut ConfigValues) -> String {
        match setting.control {
            Control::ReadOnly(Info::ConfigPath) => return self.config_path.as_deref().unwrap_or_else(|| t("Config folder unavailable")).to_owned(),
            Control::ReadOnly(Info::ConfigStatus) if self.config_encrypted && self.config_status.error().is_none() => return t("Encrypted").to_owned(),
            Control::ReadOnly(Info::ConfigStatus) => return match &self.config_status {
                ConfigStatus::Unreadable(error) | ConfigStatus::Unsaved(error) => error,
                ConfigStatus::Saving => t("Saving configuration…"),
                ConfigStatus::Missing => t(crate::config_notice::MISSING),
                _ if self.invalid_quick_pattern.is_some() => return tf("Invalid quick select pattern: {pattern}", &[("pattern", self.invalid_quick_pattern.as_deref().unwrap_or_default())]),
                _ if !self.config.hotkeys.misplaced_is_empty() => return self.config.hotkeys.reporting_warnings().collect::<Vec<_>>().join("\n"),
                ConfigStatus::Valid => t("The config file is valid"),
                ConfigStatus::Unchecked if self.config_path.is_none() => t("Config folder unavailable"),
                ConfigStatus::Unchecked => t("Checking the config file…"),
            }.to_owned(),
            Control::ReadOnly(Info::SshProfiles) => return t("Configure individual connections in Profiles and connections.").into(),
            Control::ReadOnly(Info::SyncStatus) => return self.sync_status_text(),
            Control::Text if setting.key == "sync.name" => return self.config.sync.name(&self.sync_view.machine).into(),
            _ => {}
        }
        let value = values.displayed(setting.key);
        match (setting.control, value.as_deref()) {
            (Control::Toggle, Some(Value::Boolean(on))) => if *on { t("On") } else { t("Off") }.to_owned(),
            (Control::Number { .. }, Some(Value::Integer(n))) => n.to_string(),
            (Control::Number { .. }, Some(Value::Float(f))) => number_text(*f),
            (Control::Percent { .. }, Some(Value::Float(f))) => format!("{:.0}%", f * 100.0),
            (Control::Profiles, Some(Value::String(v))) if !v.is_empty() => self.profile_named(v).map_or_else(|| v.clone(), |p| p.name.clone()),
            (Control::Choice(list), Some(Value::String(v))) => list.iter().find(|(o, _)| o.eq_ignore_ascii_case(v)).map_or_else(|| v.clone(), |(_, l)| t(l).to_owned()),
            (Control::Profiles, Some(Value::String(_))) => t("First available").into(),
            (Control::Schemes, Some(Value::String(v))) => {
                if let Some(page) = &self.settings {
                    page.schemes.iter().find(|row| row.name.eq_ignore_ascii_case(v)).map_or_else(|| v.clone(), |row| row.name.clone())
                } else {
                    self.setting_options(setting.control).into_iter().find(|(o, _)| o.eq_ignore_ascii_case(v)).map(|(_, l)| l).unwrap_or_else(|| v.clone())
                }
            }
            (Control::Table | Control::StringList, Some(value)) => format_list(setting, value),
            (_, Some(Value::String(v))) => v.clone(),
            (_, Some(Value::Boolean(b))) => b.to_string(),
            _ => String::new(),
        }
    }

    pub(crate) fn run_label(&self, action: &Action, label: &'static str) -> &'static str {
        if self.start_menu_shortcut && *action == Action::StartMenuShortcut { t("Remove shortcut") } else { t(label) }
    }

    pub(crate) fn settings_search_unfocused(&self, page: &SettingsPage) -> bool {
        page.editing() || page.focus_visible || page.extensions.editing || self.config_editor_focused()
    }

    pub(crate) fn setting_enabled(&self, setting: &Setting) -> bool {
        match setting.key {
            "appearance.background-blur" => self.config.appearance.opacity < 1.0,
            "builtin-profiles.show" => true,
            key if key.starts_with("builtin-profiles.") => self.config.builtin_profiles.show,
            _ => true,
        }
    }

    pub fn set_restart_baseline(&mut self, baseline: RestartSettings) {
        self.restart_baseline = baseline;
        self.update_restart_pending();
    }

    fn restart_pending(&self) -> bool {
        !self.config.read_only() && self.restart_baseline != RestartSettings::from_config(&self.config)
    }

    pub(crate) fn update_restart_pending(&mut self) {
        let pending = self.restart_pending();
        for page in [&mut self.settings, &mut self.settings_stash].into_iter().flatten() {
            page.restart_pending = pending;
            page.selected = page.selected.min(page.shown.len().saturating_sub(usize::from(!pending)));
        }
    }

    pub fn restart_failed(&mut self, error: &str) {
        self.toast(tf("Could not restart Aster: {error}", &[("error", error)]), std::time::Duration::from_secs(6));
    }

    pub fn shortcut_text(&self, action: Action) -> String {
        let all: Vec<String> = self.keymap.bindings_of(&action).map(format_binding).collect();
        if all.is_empty() {
            t("None").to_owned()
        } else {
            all.join(", ")
        }
    }

    pub(crate) fn apply_setting(&mut self, key: &str, value: Value) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        if key == "vault.encrypt-config" {
            if let Some(on) = value.as_bool().filter(|on| *on != self.config.vault.encrypt_config) {
                self.open_vault_dialog(DialogKind::Protect(on));
            }
            return;
        }
        if key == "sync.name" && value.as_str().is_some_and(|name| !name.is_empty() && !crate::sync::valid_name(name)) {
            if let Some(page) = self.settings.as_mut() { page.notice = Some(crate::sync::Issue::Name.message()); }
            self.dirty = true;
            return;
        }
        if let Ok(config) = set(&self.config, key, value) {
            if config != self.config {
                let store_changed = !config.sync.same_store(&self.config.sync);
                self.set_config(config);
                self.push_save_config();
                if store_changed { self.refresh_sync_page(); }
                if let Some(part) = crate::sync_settings::part(key) {
                    if self.config.sync.parts.contains(&part) {
                        if let Some(page) = &mut self.settings { page.notice = None; }
                    } else {
                        let message = if part == crate::sync::Part::Vault {
                            t("The encrypted vault stays in existing snapshots.")
                        } else {
                            t("This section stays in existing snapshots.")
                        };
                        self.settings_notice(message.into());
                    }
                }
            }
        }
        self.dirty = true;
    }

    pub fn set_font_faces(&mut self, family: String, faces: Vec<crate::font_faces::FontFace>) {
        if self.font_faces.as_ref().is_none_or(|(requested, _)| requested != &family) { return; }
        self.font_faces = Some((family, Some(faces)));
        if let Some(setting) = self.settings.as_ref().filter(|p| p.choice_menu.is_some()).and_then(|p| p.current()).filter(|s| is_font_weight(s.key)) {
            self.open_choice_menu(setting);
            self.dirty = true;
        }
    }

    pub fn font_faces_failed(&mut self, family: &str, error: &str) {
        if self.font_faces.take_if(|(requested, _)| requested == family).is_none() { return; }
        let message = tf("Cannot list the styles of {family}: {error}", &[("family", family), ("error", error)]);
        if let Some(page) = self.settings.as_mut() {
            page.notice = Some(message);
        } else {
            self.toast(message, crate::app::TOAST);
        }
        self.dirty = true;
    }

    pub fn set_font_families(&mut self, monospace: Vec<String>, all: Vec<String>) {
        self.monospace_fonts = monospace;
        self.all_fonts = all;
        self.filter_fonts();
        self.dirty = true;
    }

    pub(crate) fn reveal_selected(&mut self) {
        let Some(geo) = self.settings_target() else { return };
        let Some(page) = self.settings.as_mut() else { return };
        let colors = page.colors_page();
        let Some(layout) = page.row_layout.get_mut() else { return };
        let rows = &layout.rows;
        let Some(&i) = layout.item_rows.get(page.selected) else { return };
        let header = if i > 0 && matches!(rows[i - 1].kind, RowKind::Section(_)) { rows[i - 1].rect.h } else { 0.0 };
        let old_scroll = geo.scroll;
        let snapped = old_scroll.round();
        let mut row = rows[i].rect;
        row.y -= snapped;
        let top = row.y - header;
        page.scroll = old_scroll;
        if top < geo.list.y {
            page.scroll -= geo.list.y - top;
        } else if row.bottom() > geo.list.bottom() {
            page.scroll += row.bottom() - geo.list.bottom();
        }
        if colors && page.scroll > old_scroll {
            let list_top = geo.list.y + page.scroll - old_scroll + snapped;
            let first = rows.partition_point(|r| r.rect.bottom() <= list_top);
            if let Some(partial) = rows.get(first).filter(|r| r.rect.y < list_top && r.rect.bottom() <= rows[i].rect.y) {
                page.scroll += partial.rect.bottom() - list_top;
            }
        }
        page.scroll = page.scroll.clamp(0.0, (geo.height - geo.list.h).max(0.0));
    }
}

pub fn explorer_label() -> &'static str {
    t("Open in Aster")
}

pub fn explorer_paste_label() -> &'static str {
    t("Paste path")
}

pub(crate) const TRAY_MENU: [(&str, Action); 2] = [("New window", Action::NewWindow), ("Quit", Action::Quit)];

pub fn restart_pending_launch() -> &'static str {
    t("A launch is pending. Try restarting again after it opens.")
}

pub fn restart_unsaved() -> &'static str {
    t("Save the settings before restarting")
}

pub fn tray_menu_labels() -> [&'static str; 2] {
    TRAY_MENU.map(|(label, _)| t(label))
}

#[cfg(test)]
#[path = "../test/settings.rs"]
mod tests;
