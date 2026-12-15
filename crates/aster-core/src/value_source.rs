use crate::config::Config;
use crate::i18n::{t, tf};
use crate::profile::{group_chain, Profile, ProfileDefaults};

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Default,
    PlatformDefault,
    PlatformLayer,
    ConfigFile,
    Included(String),
}

#[cfg(test)]
impl Source {
    pub fn label(&self) -> Option<String> {
        match self {
            Self::Default => None,
            Self::PlatformLayer => Some(tf("Value from [{name}]", &[("name", crate::config_layers::SYSTEM)])),
            Self::PlatformDefault => Some(t("Default for this system").to_owned()),
            Self::ConfigFile => Some(t("Set in config file").to_owned()),
            Self::Included(name) => Some(tf("Set in {file}", &[("file", name)])),
        }
    }
}

#[cfg(test)]
pub(crate) struct Sources {
    current: Option<toml::Value>,
    defaults: Option<toml::Value>,
    sync: Vec<crate::sync::Part>,
    default_sync: Vec<crate::sync::Part>,
    included: Vec<crate::config::IncludedFile>,
    layers: Option<std::sync::Arc<crate::config_layers::Layers>>,
}

#[cfg(test)]
fn lookup<'a>(root: Option<&'a toml::Value>, key: &str) -> Option<&'a toml::Value> {
    key.split('.').try_fold(root?, |at, part| at.get(part))
}

#[cfg(test)]
impl Sources {
    pub fn new(config: &Config) -> Self {
        let defaults = Config::default();
        Self { current: toml::Value::try_from(config).ok(), defaults: toml::Value::try_from(&defaults).ok(), sync: config.sync.parts.clone(), default_sync: defaults.sync.parts, included: config.included.clone(), layers: config.layers.clone() }
    }

    pub fn of(&self, key: &str) -> Source {
        let source_key = if crate::sync_settings::part(key).is_some() { "sync.parts" } else { key };
        if self.layers.as_ref().is_some_and(|layer| layer.overrides(source_key)) { return Source::PlatformLayer; }
        let changed = match crate::sync_settings::part(key) {
            Some(part) => self.sync.contains(&part) != self.default_sync.contains(&part),
            None => lookup(self.current.as_ref(), key) != lookup(self.defaults.as_ref(), key),
        };
        let current = lookup(self.current.as_ref(), key);
        let from_include = self.included.iter().rev().find_map(|file| {
            let value = key.split('.').try_fold(None::<&toml::Value>, |at, part| match at {
                None => file.table.get(part).map(Some),
                Some(value) => value.get(part).map(Some),
            }).flatten()?;
            Some((file.name.clone(), Some(value) == current))
        });
        if let Some((name, true)) = from_include.filter(|_| changed) {
            Source::Included(name)
        } else if changed {
            Source::ConfigFile
        } else if crate::config_defaults::os_default_keys().contains(&key) {
            Source::PlatformDefault
        } else {
            Source::Default
        }
    }
}

#[cfg(test)]
pub(crate) fn setting_source(config: &Config, key: &str) -> Source {
    Sources::new(config).of(key)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileOrigin {
    Group(String),
    Defaults(&'static str),
}

impl ProfileOrigin {
    pub fn describe(&self, value: &str) -> String {
        match self {
            Self::Group(name) => tf("Inherit · {value} from group {group}", &[("value", value), ("group", name)]),
            Self::Defaults(kind) => tf("Inherit · {value} from {kind} defaults", &[("value", value), ("kind", kind_label(kind))]),
        }
    }
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "ssh" => t("SSH"),
        "serial" => t("Serial"),
        "socket" => t("Network"),
        _ => t("Local"),
    }
}

pub fn profile_origin<T>(profile: &Profile, config: &Config, pick: impl Fn(&ProfileDefaults) -> Option<T>) -> Option<(T, ProfileOrigin)> {
    let kind = profile.defaults_kind()?;
    if let Some(name) = profile.group.as_deref().map(str::trim).filter(|g| !g.is_empty()) {
        for group in group_chain(name, config) {
            if let Some(value) = group.defaults.get(kind).and_then(&pick) {
                return Some((value, ProfileOrigin::Group(group.name.clone())));
            }
        }
    }
    config.profile_defaults.get(kind).and_then(&pick).map(|value| (value, ProfileOrigin::Defaults(kind)))
}

#[cfg(test)]
#[path = "../test/value_source.rs"]
mod tests;
