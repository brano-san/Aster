use serde::Deserialize;
use std::collections::{BTreeSet, HashSet};

#[derive(Clone, Copy, Debug, Deserialize, serde::Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    #[serde(rename = "pane.write")] PaneWrite,
    #[serde(rename = "clipboard.set")] ClipboardSet,
    #[serde(rename = "pane.output")] PaneOutput,
    #[serde(rename = "command.run")] CommandRun,
    #[serde(rename = "profiles.list")] ProfilesList,
}

impl Permission {
    pub fn name(self) -> &'static str {
        match self { Self::PaneWrite => "pane.write", Self::ClipboardSet => "clipboard.set", Self::PaneOutput => "pane.output",
            Self::CommandRun => "command.run", Self::ProfilesList => "profiles.list" }
    }
}

pub type Permissions = BTreeSet<Permission>;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    pub command: Option<String>,
    pub permissions: Option<Permissions>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub commands: Vec<Command>,
    #[serde(default)]
    pub schemes: Vec<SchemeFile>,
    #[serde(default)]
    pub profiles: Profiles,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Command {
    pub id: String,
    pub title: String,
    pub shortcut: Option<String>,
    pub menu: Option<Menu>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Menu {
    Terminal,
    Tab,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct SchemeFile {
    pub file: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Profiles {
    #[serde(default)]
    pub provider: bool,
}

#[derive(Debug)]
pub enum ManifestError {
    Syntax(toml::de::Error),
    Id(String),
    Duplicate(String),
    Identity,
    Command(String),
    Path(String),
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Syntax(error) => write!(f,"{error}"),
            Self::Id(id) => write!(f,"Invalid extension id: {id}"),
            Self::Duplicate(id) => write!(f,"Duplicate extension id: {id}"),
            Self::Identity => f.write_str("Extension name and version must not be empty"),
            Self::Command(id) => write!(f,"Invalid or repeated command id or title: {id}"),
            Self::Path(path) => write!(f,"Invalid extension path: {path}"),
        }
    }
}

impl Manifest {
    pub fn requested(&self) -> Permissions {
        self.permissions.clone().unwrap_or_else(|| [Permission::PaneWrite, Permission::ClipboardSet, Permission::CommandRun, Permission::ProfilesList].into_iter().collect())
    }
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::parse_checked(text).map_err(|error| error.to_string())
    }

    pub fn parse_checked(text: &str) -> Result<Self, ManifestError> {
        let manifest: Self = toml::from_str(text).map_err(ManifestError::Syntax)?;
        if !valid_id(&manifest.id) {
            return Err(ManifestError::Id(manifest.id));
        }
        if manifest.name.trim().is_empty() || manifest.version.trim().is_empty() {
            return Err(ManifestError::Identity);
        }
        if let Some(command) = &manifest.command {
            relative_path(command).map_err(|_| ManifestError::Path(command.clone()))?;
        }
        let prefix = format!("{}.", manifest.id);
        let mut commands = HashSet::new();
        for command in &manifest.commands {
            if !command.id.strip_prefix(&prefix).is_some_and(|suffix| !suffix.trim().is_empty())
                || command.title.trim().is_empty() || !commands.insert(&command.id) {
                return Err(ManifestError::Command(command.id.clone()));
            }
        }
        for scheme in &manifest.schemes {
            relative_path(&scheme.file).map_err(|_| ManifestError::Path(scheme.file.clone()))?;
        }
        Ok(manifest)
    }
}

pub fn valid_id(id: &str) -> bool {
    id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'.'))
        && valid_component(id)
}

pub fn relative_path(path: &str) -> Result<(), String> {
    if path.split(['/', '\\']).all(valid_component) {
        Ok(())
    } else {
        Err(format!("Invalid extension path: {path}"))
    }
}

fn valid_component(part: &str) -> bool {
    if part.is_empty() || part.ends_with(['.', ' ']) || part.chars().any(|c| c.is_control() || "<>:\"|?*".contains(c)) {
        return false;
    }
    let base = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    !matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !base.strip_prefix("COM").or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|number| matches!(number, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

#[cfg(test)]
#[path = "../test/manifest.rs"]
mod tests;
