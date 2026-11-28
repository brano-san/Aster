use crate::config::Config;
use crate::i18n::{t, tf};
use crate::profile::{group_chain, Profile, ProfileDefaults};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Default,
    PlatformDefault,
    ConfigFile,
}

impl Source {
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::PlatformDefault => Some(t("Default for this system")),
            Self::ConfigFile => Some(t("Set in config file")),
        }
    }
}

pub struct Sources {
    current: Option<toml::Value>,
    defaults: Option<toml::Value>,
    sync: Vec<crate::sync::Part>,
    default_sync: Vec<crate::sync::Part>,
}

fn lookup<'a>(root: Option<&'a toml::Value>, key: &str) -> Option<&'a toml::Value> {
    key.split('.').try_fold(root?, |at, part| at.get(part))
}

impl Sources {
    pub fn new(config: &Config) -> Self {
        let defaults = Config::default();
        Self { current: toml::Value::try_from(config).ok(), defaults: toml::Value::try_from(&defaults).ok(), sync: config.sync.parts.clone(), default_sync: defaults.sync.parts }
    }

    pub fn of(&self, key: &str) -> Source {
        let changed = match crate::sync_settings::part(key) {
            Some(part) => self.sync.contains(&part) != self.default_sync.contains(&part),
            None => lookup(self.current.as_ref(), key) != lookup(self.defaults.as_ref(), key),
        };
        if changed {
            Source::ConfigFile
        } else if crate::config_defaults::os_default_keys().contains(&key) {
            Source::PlatformDefault
        } else {
            Source::Default
        }
    }
}

pub fn setting_source(config: &Config, key: &str) -> Source {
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
