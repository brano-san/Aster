use crate::config_schema::{self, CURRENT};
use crate::i18n::{t, tf};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use toml::{Table, Value};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    #[default]
    Off,
    Folder,
    Git,
    Https,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Preferences {
    pub backend: Backend,
    pub folder: String,
    pub repository: String,
    pub url: String,
    pub name: String,
    pub parts: Vec<Part>,
    pub automatic: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self { backend: Backend::Off, folder: String::new(), repository: String::new(), url: String::new(), name: String::new(),
            parts: Part::DEFAULT.to_vec(), automatic: false }
    }
}

impl Preferences {
    pub fn store_addresses(&self) -> (&str, &str, &str) {
        match self.backend {
            Backend::Off => ("", "", ""),
            Backend::Folder => (&self.folder, "", ""),
            Backend::Git => ("", &self.repository, ""),
            Backend::Https => ("", "", &self.url),
        }
    }

    pub fn same_store(&self, other: &Self) -> bool {
        self.backend == other.backend && self.store_addresses() == other.store_addresses()
    }

    pub fn same_target(&self, other: &Self) -> bool {
        self.same_store(other) && self.name == other.name && self.parts == other.parts
    }

    pub fn ready(&self) -> bool {
        match self.backend {
            Backend::Off => false,
            Backend::Folder => !self.folder.trim().is_empty(),
            Backend::Git => !self.repository.trim().is_empty(),
            Backend::Https => crate::extensions::https_url(self.url.trim()),
        }
    }

    pub fn name<'a>(&'a self, machine: &'a str) -> &'a str {
        let name = self.name.trim();
        if name.is_empty() { machine } else { name }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    List,
    Automatic,
    Download(String),
    Upload { name: String, new: bool },
    Delete(String),
    KeepLocal(Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub machine: String,
    pub modified: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Issue {
    Unavailable,
    StorePath,
    GitMissing,
    Git(&'static str),
    Name,
    Exists,
    Missing,
    Changed,
    StoreChanged,
    HttpConflict(Option<String>),
    MissingToken,
    Http(u16),
    Request,
    Token,
    CredentialWrite,
    Encoding,
    StrongTag,
    Transport,
    Io(String),
    Snapshot(String),
}

impl Issue {
    pub fn message(&self) -> String {
        match self {
            Self::Unavailable => t("Config sync is unavailable").into(),
            Self::StorePath => t("The sync store path is unavailable").into(),
            Self::Request => t("Invalid HTTPS request").into(),
            Self::Token => t("Invalid bearer token").into(),
            Self::CredentialWrite => t("Credential store write failed").into(),
            Self::Encoding => t("Invalid UTF-8 snapshot").into(),
            Self::StrongTag => t("A strong ETag is required to update this resource").into(),
            Self::Transport => t("HTTPS transfer failed").into(),
            Self::Http(status) => tf("HTTP response {status}", &[("status", &status.to_string())]),
            Self::MissingToken => t("Set the sync token in the system credential store").into(),
            Self::HttpConflict(_) => t("The remote configuration changed").into(),
            Self::GitMissing => t("Git was not found on PATH").into(),
            Self::Git(operation) => tf("Git {operation} failed", &[("operation", operation)]),
            Self::Name => t("Enter a valid configuration name").into(),
            Self::Exists => t("A configuration with this name already exists").into(),
            Self::Missing => t("The configuration snapshot no longer exists").into(),
            Self::Changed => t("The local configuration changed during sync. Try again.").into(),
            Self::StoreChanged => t("The snapshot changed in the store during sync. Try again.").into(),
            Self::Io(error) => tf("Cannot access the sync store: {error}", &[("error", error)]),
            Self::Snapshot(error) => error.clone(),
        }
    }
}

impl From<std::io::Error> for Issue {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub entries: Vec<Entry>,
    pub saved: Option<u64>,
    pub synced: Option<u64>,
    pub conflict: Option<String>,
    pub git_conflicts: Vec<String>,
    pub applied: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Idle,
    Syncing,
    Synced(u64),
    Error(Issue),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    pub machine: String,
    pub status: Status,
    pub synced: Option<u64>,
    pub entries: Vec<Entry>,
    pub conflict: Option<String>,
    pub git_conflicts: Vec<String>,
    pub unresolved: Option<RemoteConflict>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteConflict {
    pub tag: Option<String>,
}

impl View {
    pub fn begin(&mut self, operation: &Operation) {
        if !matches!(operation, Operation::List | Operation::Automatic) { self.unresolved = None; }
        self.status = Status::Syncing;
    }

    pub fn finish(&mut self, status: Status) {
        match &status {
            Status::Error(Issue::HttpConflict(tag)) => self.unresolved = Some(RemoteConflict { tag: tag.clone() }),
            Status::Synced(_) => self.unresolved = None,
            _ => {}
        }
        self.status = status;
    }

    pub fn retarget(&mut self) {
        self.entries.clear();
        self.synced = None;
        self.conflict = None;
        self.git_conflicts.clear();
        self.unresolved = None;
    }

    pub fn allows_automatic(&self) -> bool {
        self.unresolved.is_none()
    }
}

pub(crate) fn git_conflict_message(names: &[String]) -> String {
    tf("Git sync preserved local snapshots as {names}.", &[("names", &names.join(", "))])
}

impl crate::app::App {
    pub fn set_sync_view(&mut self, view: View) {
        if view != self.sync_view {
            let changed = view.unresolved != self.sync_view.unresolved;
            self.sync_view = view;
            self.refresh_sync_rows();
            if self.sync_view.unresolved.is_none() {
                self.withdraw_sync_conflict();
            } else if self.sync_conflict_open() {
                if changed { self.guard_replaced_prompt(crate::pointer::Owner::Overlay); }
            } else {
                self.sync_conflict_waiting |= changed;
                self.offer_sync_conflict();
            }
            self.dirty = true;
        }
    }

    pub fn notify_sync_conflict(&mut self, name: &str) {
        self.notify_sync_conflict_body(tf("Remote settings applied. Local settings saved as {name}.", &[("name", name)]));
    }

    pub fn notify_git_sync_conflicts(&mut self, names: &[String]) {
        self.notify_sync_conflict_body(git_conflict_message(names));
    }

    fn notify_sync_conflict_body(&mut self, body: String) {
        self.push(crate::app::Effect::Notify(crate::notifications::Notification {
            target: self.window_notification_target(),
            withdrawn: None,
            title: t("Configuration sync conflict").into(),
            body,
            action: t("Open").into(),
        }));
    }
}

pub fn valid_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 220 || name.trim() != name || name.ends_with('.') ||
        name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*')) {
        return false;
    }
    !aster_proto::remote_path::device_name(name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    Shortcuts,
    Appearance,
    Profiles,
    Terminal,
    Vault,
}

impl Part {
    pub const ALL: [Self; 5] = [Self::Shortcuts, Self::Appearance, Self::Profiles, Self::Terminal, Self::Vault];
    pub const DEFAULT: [Self; 4] = [Self::Shortcuts, Self::Appearance, Self::Profiles, Self::Terminal];

    fn keys(self) -> &'static [&'static str] {
        match self {
            Self::Shortcuts => &["hotkeys", "key-tables", "macros"],
            Self::Appearance => &["appearance", "colors", "color-schemes", "window", "dock", "font"],
            Self::Profiles => &["profiles", "hidden-profiles", "builtin-profiles", "groups", "profile-defaults", "tab-rules", "tab-rules-override-profile"],
            Self::Terminal => &["terminal", "ssh", "panes", "mouse", "accessibility", "clipboard", "quick-select", "snippets", "highlights", "privacy", "logging",
                "notifications", "palette", "picker", "power", "extensions"],
            Self::Vault => &["vault"],
        }
    }
}

const UNLISTED_SECTIONS: [&str; 16] = ["hotkeys", "appearance", "colors", "color-schemes", "window", "dock", "profiles", "hidden-profiles", "builtin-profiles",
    "groups", "profile-defaults", "terminal", "ssh", "panes", "mouse", "vault"];

pub type Sections = BTreeMap<String, String>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metadata {
    pub machine: String,
    pub saved: u64,
    pub schema: u32,
}

#[derive(Serialize, Deserialize)]
struct Header {
    machine: String,
    saved: u64,
    schema: u32,
    #[serde(default)]
    parts: Option<Vec<Part>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sections: Option<Sections>,
}

impl Header {
    fn origin(&self, section: &str) -> Option<&str> {
        self.sections.as_ref().map_or_else(|| UNLISTED_SECTIONS.contains(&section).then_some(""), |sections| sections.get(section).map(String::as_str))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Upload,
    Download,
    Conflict,
    Nothing,
}

pub fn decide(local_changed: bool, remote_changed: bool) -> Direction {
    match (local_changed, remote_changed) {
        (true, true) => Direction::Conflict,
        (true, false) => Direction::Upload,
        (false, true) => Direction::Download,
        (false, false) => Direction::Nothing,
    }
}

fn invalid_document() -> String {
    t("Invalid configuration snapshot").into()
}

fn read_header(table: &Table) -> Result<Header, String> {
    table.get("sync").cloned().ok_or_else(invalid_document)?.try_into().map_err(|_| invalid_document())
}

pub fn metadata(text: &str) -> Result<Metadata, String> {
    let Header { machine, saved, schema, .. } = read_header(&toml::from_str(text).map_err(|_| invalid_document())?)?;
    Ok(Metadata { machine, saved, schema })
}

pub fn same_snapshot(a: &str, b: &str) -> bool {
    fn without_time(text: &str) -> Option<Table> {
        let mut table: Table = toml::from_str(text).ok()?;
        let header = table.get_mut("sync")?.as_table_mut()?;
        header.remove("saved");
        header.remove("machine");
        Some(table)
    }
    without_time(a).is_some_and(|a| without_time(b).as_ref() == Some(&a))
}

fn check_schema(schema: u32) -> Result<(), String> {
    if schema > CURRENT {
        return Err(tf("Sync schema {version} is newer than this build supports", &[("version", &schema.to_string())]));
    }
    Ok(())
}

fn read_local(text: &str) -> Result<Table, String> {
    let value: Value = toml::from_str(text).map_err(|_| invalid_document())?;
    let schema = config_schema::version(&value).ok_or_else(invalid_document)?;
    check_schema(schema)?;
    let Value::Table(table) = config_schema::migrate(value, schema) else { return Err(invalid_document()) };
    Ok(table)
}

fn shared_field(table: &str, key: &str) -> bool {
    if table == "vault" { return key == "sealed"; }
    if matches!(key, "portable" | "portable-path" | "portable-dir") { return false; }
    !matches!((table, key),
        ("window" | "appearance", "x" | "y" | "left" | "top" | "width" | "height" | "position" | "size" | "maximized" | "monitor")
        | ("appearance", "background-image")
        | ("dock", "screen")
        | ("logging", "folder")
        | ("extensions", "disabled")
        | ("ssh", "agent-pipe" | "windows-agent" | "x11-display")
    )
}

fn validate_seal(value: &Value) -> Result<(), String> {
    let sealed = value.as_str().ok_or_else(invalid_document)?;
    if sealed.is_empty() { return Ok(()); }
    if sealed.strip_prefix("aster-vault:1:").is_some_and(|payload| {
        let content = payload.trim_end_matches('=');
        payload.len() >= 76 && payload.len() % 4 == 0 && payload.len() - content.len() <= 2
            && content.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
    }) {
        return Ok(());
    }
    Err(t("The sync snapshot requires an encrypted vault").into())
}

fn filter_shared(key: &str, value: &Value) -> Result<Option<Value>, String> {
    if key == "vault" {
        let vault = value.as_table().ok_or_else(invalid_document)?;
        if let Some(seal) = vault.get("sealed") { validate_seal(seal)?; }
    }
    match value {
        Value::Table(table) => {
            let fields: Table = table.iter().filter(|(field, _)| shared_field(key, field)).map(|(k, v)| (k.clone(), v.clone())).collect();
            Ok((!fields.is_empty()).then_some(Value::Table(fields)))
        }
        value => Ok(Some(value.clone())),
    }
}

pub fn extract(local_toml: &str, parts: &[Part]) -> String {
    extract_at(local_toml, parts, "", 0).unwrap_or_default()
}

pub fn extract_at(local_toml: &str, parts: &[Part], machine: &str, saved: u64) -> Result<String, String> {
    let sections = parts.iter().flat_map(|part| part.keys()).map(|&key| (key.to_owned(), String::new())).collect();
    write_snapshot(local_toml, Header { machine: machine.into(), saved, schema: CURRENT, parts: Some(parts.to_vec()), sections: Some(sections) })
}

pub fn extract_covered(local_toml: &str, parts: &[Part], sections: Option<&Sections>) -> Result<String, String> {
    write_snapshot(local_toml, Header { machine: String::new(), saved: 0, schema: CURRENT, parts: Some(parts.to_vec()), sections: sections.cloned() })
}

pub fn covered_sections(parts: &[Part], listed: Option<&Sections>) -> Sections {
    listed.cloned().unwrap_or_else(|| UNLISTED_SECTIONS.iter().filter(|key| parts.iter().any(|part| part.keys().contains(key))).map(|&key| (key.to_owned(), String::new())).collect())
}

fn write_snapshot(local_toml: &str, header: Header) -> Result<String, String> {
    let local = read_local(local_toml)?;
    let mut snapshot = Table::new();
    for &key in header.parts.iter().flatten().flat_map(|part| part.keys()).filter(|key| header.origin(key).is_some()) {
        if let Some(value) = local.get(key).map(|value| filter_shared(key, value)).transpose()?.flatten() {
            snapshot.insert(key.into(), value);
        }
    }
    snapshot.insert("sync".into(), Value::try_from(header).map_err(|_| invalid_document())?);
    toml::to_string_pretty(&snapshot).map_err(|_| invalid_document())
}

#[derive(Debug, Default)]
pub struct Plan {
    pub kept: String,
    pub taken: String,
    pub agreed: Sections,
    pub announced: Sections,
    pub unpublished: bool,
    adopted: Vec<String>,
    differs: bool,
    clash: bool,
}

impl Plan {
    pub fn new(local_toml: &str, remote_toml: Option<&str>, parts: &[Part], covered: &Sections, origin: &str) -> Result<Self, String> {
        let shared = |text: &str| extract_at(text, parts, "", 0).and_then(|text| toml::from_str::<Table>(&text).map_err(|_| invalid_document()));
        let mine = shared(local_toml)?;
        let theirs = remote_toml.map(|remote| shared(&merge("", remote, parts)?)).transpose()?.unwrap_or_default();
        let mut remote: Table = toml::from_str(remote_toml.unwrap_or_default()).map_err(|_| invalid_document())?;
        let header = remote_toml.map(|_| read_header(&remote)).transpose()?;
        let mut plan = Self::default();
        for (part, &key) in parts.iter().flat_map(|part| part.keys().iter().map(move |key| (part, key))) {
            let carried = header.as_ref().filter(|header| header.parts.as_ref().is_none_or(|parts| parts.contains(part))).and_then(|header| header.origin(key));
            let known = covered.get(key).is_some_and(|base| carried.is_none_or(|other| base == other || base.is_empty() || other.is_empty()));
            let (own, other) = (mine.get(key), theirs.get(key));
            if carried.is_some() || known || own.is_some() { plan.announced.insert(key.into(), carried.unwrap_or(origin).into()); }
            let Some(carried) = carried else {
                plan.unpublished |= own.is_some();
                continue;
            };
            if own != other && !known && other.is_none() {
                plan.unpublished = true;
            } else {
                if own != other {
                    if known { plan.differs = true; } else if own.is_some() { plan.clash = true; } else { plan.adopted.push(key.into()); }
                }
                plan.agreed.insert(key.into(), carried.into());
            }
        }
        let Some(mut header) = header else { return Ok(Self { kept: local_toml.to_owned(), taken: local_toml.to_owned(), ..plan }) };
        let mut take = |sections: Sections| {
            header.sections = Some(sections);
            remote.insert("sync".into(), Value::try_from(&header).map_err(|_| invalid_document())?);
            merge(local_toml, &toml::to_string(&remote).map_err(|_| invalid_document())?, parts)
        };
        plan.taken = take(plan.agreed.clone())?;
        plan.kept = if plan.adopted.is_empty() { local_toml.to_owned() } else { take(plan.adopted.iter().map(|name| (name.clone(), String::new())).collect())? };
        Ok(plan)
    }

    pub fn settled(&self) -> bool { !self.clash && !self.differs && !self.unpublished && self.adopted.is_empty() }

    pub fn direction(&self, local_changed: bool, remote_changed: bool) -> Direction {
        if self.clash { return Direction::Conflict; }
        match decide(local_changed && (self.differs || self.unpublished), remote_changed && self.differs) {
            Direction::Nothing if self.unpublished => Direction::Upload,
            direction => direction,
        }
    }

    pub fn snapshot(&self, parts: &[Part], machine: &str, saved: u64) -> Result<String, String> {
        write_snapshot(&self.kept, Header { machine: machine.into(), saved, schema: CURRENT, parts: Some(parts.to_vec()), sections: Some(self.announced.clone()) })
    }

    pub fn sent(&self) -> Sections { self.announced.iter().filter(|(name, _)| !self.adopted.contains(name)).map(|(name, origin)| (name.clone(), origin.clone())).collect() }
}

pub fn merge(local_toml: &str, remote_toml: &str, parts: &[Part]) -> Result<String, String> {
    let mut local = read_local(local_toml)?;
    let remote: Table = toml::from_str(remote_toml).map_err(|_| invalid_document())?;
    let header = read_header(&remote)?;
    check_schema(header.schema)?;
    let remote = config_schema::migrate(Value::Table(remote), header.schema);
    for &part in parts {
        if header.parts.as_ref().is_some_and(|parts| !parts.contains(&part)) { continue; }
        for &key in part.keys().iter().filter(|key| header.origin(key).is_some()) {
            let mut next = remote.get(key).map(|value| filter_shared(key, value)).transpose()?.flatten();
            if let Some(previous) = local.remove(key).and_then(|value| match value { Value::Table(table) => Some(table), _ => None }) {
                let fields = previous.into_iter().filter(|(field, _)| !shared_field(key, field)).collect::<Table>();
                if !fields.is_empty() {
                    let target = next.get_or_insert_with(|| Value::Table(Table::new())).as_table_mut().ok_or_else(invalid_document)?;
                    target.extend(fields);
                }
            }
            if let Some(value) = next { local.insert(key.into(), value); }
        }
    }
    write_local(local)
}

pub fn rebase_settings(base: &crate::config::Config, edited: &crate::config::Config, disk: &crate::config::Config) -> Result<crate::config::Config, String> {
    let base = Table::try_from(base).map_err(|_| invalid_document())?;
    let edited = Table::try_from(edited).map_err(|_| invalid_document())?;
    let mut document = Table::try_from(disk).map_err(|_| invalid_document())?;
    apply_edits(&base, &edited, &mut document);
    let mut config: crate::config::Config = document.try_into().map_err(|_| invalid_document())?;
    config.layers.clone_from(&disk.layers);
    config.included.clone_from(&disk.included);
    config.version = disk.version;
    Ok(config)
}

fn apply_edits(base: &Table, edited: &Table, disk: &mut Table) {
    disk.retain(|key, _| !base.contains_key(key) || edited.contains_key(key));
    for (key, value) in edited {
        let old = base.get(key);
        if old == Some(value) { continue; }
        if let (None | Some(Value::Table(_)), Value::Table(edited), Some(Value::Table(disk))) = (old, value, disk.get_mut(key)) {
            apply_edits(old.and_then(Value::as_table).unwrap_or(&Table::new()), edited, disk);
        } else if let Some(merged) = disk.get(key).and_then(|disk| merge_edited_items(key, old?, value, disk)) {
            disk.insert(key.clone(), merged);
        } else {
            disk.insert(key.clone(), value.clone());
        }
    }
}

fn merge_edited_items(key: &str, base: &Value, edited: &Value, disk: &Value) -> Option<Value> {
    let field = match key {
        "profiles" | "groups" => "id",
        "color-schemes" => "name",
        _ => return None,
    };
    let base = OrderedItems::new(base.as_array()?, field)?;
    let edited = OrderedItems::new(edited.as_array()?, field)?;
    let disk = OrderedItems::new(disk.as_array()?, field)?;
    let (first, last) = if base.order == edited.order { (&disk.order, &edited.order) } else { (&edited.order, &disk.order) };
    let mut seen = BTreeSet::new();
    let mut merged = Vec::new();
    for &id in first.iter().chain(last).filter(|&&id| seen.insert(id)) {
        let original = base.items.get(id).copied();
        let change = edited.items.get(id).copied();
        let current = disk.items.get(id).copied();
        let value = match (original, change, current) {
            (old, new, current) if old == new => current.cloned(),
            (Some(Value::Table(old)), Some(Value::Table(new)), Some(Value::Table(current))) => {
                let mut current = current.clone();
                apply_edits(old, new, &mut current);
                Some(Value::Table(current))
            }
            (_, new, _) => new.cloned(),
        };
        merged.extend(value);
    }
    Some(Value::Array(merged))
}

struct OrderedItems<'a> {
    order: Vec<&'a str>,
    items: BTreeMap<&'a str, &'a Value>,
}

impl<'a> OrderedItems<'a> {
    fn new(values: &'a [Value], field: &str) -> Option<Self> {
        let mut order = Vec::with_capacity(values.len());
        let mut items = BTreeMap::new();
        for value in values {
            let id = value.get(field)?.as_str()?;
            if id.is_empty() || items.insert(id, value).is_some() { return None; }
            order.push(id);
        }
        Some(Self { order, items })
    }
}

fn write_local(mut local: Table) -> Result<String, String> {
    local.remove("version");
    let body = toml::to_string_pretty(&local).map_err(|_| invalid_document())?;
    Ok(if body.is_empty() { format!("version = {CURRENT}\n") } else { format!("version = {CURRENT}\n\n{body}") })
}

pub fn date(seconds: u64) -> String {
    let (year, month, day) = crate::files::utc_date_parts(seconds);
    format!("{year:04}-{month:02}-{day:02}")
}

pub fn conflict_name(name: &str, saved: u64) -> String {
    format!("{name} (conflict {})", date(saved))
}

#[cfg(test)]
#[path = "../test/sync.rs"]
mod tests;
