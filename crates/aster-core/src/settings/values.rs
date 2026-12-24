use crate::config::Config;
use toml::Value;
use super::catalog::{Control, Setting};

pub(crate) fn color_value(text: &str) -> Option<aster_gfx::render::Color> {
    let text = text.trim().strip_prefix('#')?;
    if text.len() != 6 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(text, 16).ok().map(aster_gfx::render::Color::rgb)
}

pub fn get(config: &Config, key: &str) -> Option<Value> {
    ConfigValues::new(config).get(key).map(std::borrow::Cow::into_owned)
}

pub(crate) enum DisplayEntry {
    Raw(Value),
    Formatted(String),
}

pub(crate) type DisplayValues = std::collections::HashMap<&'static str, DisplayEntry>;

#[cfg(test)]
thread_local! { pub(super) static LIST_FORMATS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

pub(super) fn format_list(setting: &Setting, value: &Value) -> String {
    #[cfg(test)]
    LIST_FORMATS.set(LIST_FORMATS.get() + 1);
    if matches!(setting.control, Control::Table) || matches!(setting.key, "quick-select.patterns" | "terminal.font-ranges") {
        return value.to_string();
    }
    let Some(items) = value.as_array() else { return String::new() };
    if setting.key == "palette.hidden-commands" { return crate::setting_edit::display_ids(items); }
    items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
}

pub(crate) struct ConfigValues<'a> {
    pub(crate) display: Option<DisplayValues>,
    config: &'a Config,
    pub(super) root: Option<Option<Value>>,
    pub(super) sections: Vec<(&'static str, Option<Value>)>,
}

fn config_section(config: &Config, name: &str) -> Option<(&'static str, Option<Value>)> {
    fn value(section: &impl serde::Serialize) -> Option<Value> {
        Value::try_from(section).ok()
    }
    Some(match name {
        "clipboard" => ("clipboard", value(&config.clipboard)),
        "font" => ("font", value(&config.font)),
        "logging" => ("logging", value(&config.logging)),
        "mouse" => ("mouse", value(&config.mouse)),
        "privacy" => ("privacy", value(&config.privacy)),
        "window" => ("window", value(&config.window)),
        "power" => ("power", value(&config.power)),
        "key-tables" => ("key-tables", value(&config.key_tables)),
        "tab-rules-override-profile" => ("tab-rules-override-profile", value(&config.tab_rules_override_profile)),
        "accessibility" => ("accessibility", value(&config.accessibility)),
        "quick-select" => ("quick-select", value(&config.quick_select)),
        "palette" => ("palette", value(&config.palette)),
        "terminal" => ("terminal", value(&config.terminal)),
        "appearance" => ("appearance", value(&config.appearance)),
        "colors" => ("colors", value(&config.colors)),
        "panes" => ("panes", value(&config.panes)),
        "notifications" => ("notifications", value(&config.notifications)),
        "dock" => ("dock", value(&config.dock)),
        "vault" => ("vault", value(&config.vault)),
        "sync" => ("sync", value(&config.sync)),
        "ssh" => ("ssh", value(&config.ssh)),
        "system" => ("system", value(&config.system)),
        "updates" => ("updates", value(&config.updates)),
        "extensions" => ("extensions", value(&config.extensions)),
        "picker" => ("picker", value(&config.picker)),
        "builtin-profiles" => ("builtin-profiles", value(&config.builtin_profiles)),
        _ => return None,
    })
}

impl<'a> ConfigValues<'a> {
    pub(crate) fn new(config: &'a Config) -> Self {
        Self { config, root: None, sections: Vec::new(), display: None }
    }

    fn cached(&mut self, key: &'static str) -> Option<&mut DisplayEntry> {
        if !self.display.as_ref()?.contains_key(key) {
            let value = self.get(key)?.into_owned();
            self.display.as_mut()?.insert(key, DisplayEntry::Raw(value));
        }
        self.display.as_mut()?.get_mut(key)
    }

    pub(crate) fn displayed(&mut self, key: &'static str) -> Option<std::borrow::Cow<'_, Value>> {
        if self.display.is_none() || matches!(self.display.as_ref()?.get(key), Some(DisplayEntry::Formatted(_))) { return self.get(key); }
        match self.cached(key)? {
            DisplayEntry::Raw(value) => Some(std::borrow::Cow::Borrowed(value)),
            DisplayEntry::Formatted(_) => unreachable!(),
        }
    }

    pub(crate) fn list_text(&mut self, setting: &Setting) -> &str {
        let Some(entry) = self.cached(setting.key) else { return "" };
        if let DisplayEntry::Raw(value) = entry { *entry = DisplayEntry::Formatted(format_list(setting, value)); }
        let DisplayEntry::Formatted(text) = entry else { unreachable!() };
        text
    }

    pub(crate) fn get(&mut self, key: &str) -> Option<std::borrow::Cow<'_, Value>> {
        match key {
            "vault.encrypt-config" => return Some(std::borrow::Cow::Owned(Value::Boolean(self.config.vault.encrypt_config))),
            "vault.remember-minutes" => return Some(std::borrow::Cow::Owned(Value::Integer(self.config.vault.remember_minutes.into()))),
            _ => {}
        }
        if let Some(part) = crate::sync_settings::part(key) {
            return Some(std::borrow::Cow::Owned(Value::Boolean(self.config.sync.parts.contains(&part))));
        }
        let config = self.config;
        let (top, rest) = key.split_once('.').map_or((key, None), |(top, rest)| (top, Some(rest)));
        let at = match self.sections.iter().position(|(name, _)| *name == top) {
            Some(index) => self.sections[index].1.as_ref(),
            None => match config_section(config, top) {
                Some(section) => {
                    self.sections.push(section);
                    self.sections.last().and_then(|(_, value)| value.as_ref())
                }
                None => {
                    let root = self.root.get_or_insert_with(|| Value::try_from(config).ok()).as_ref()?;
                    return key.split('.').try_fold(root, |at, part| at.get(part)).map(std::borrow::Cow::Borrowed);
                }
            },
        }?;
        rest.map_or(Some(at), |rest| rest.split('.').try_fold(at, |at, part| at.get(part))).map(std::borrow::Cow::Borrowed)
    }
}

pub fn set(config: &Config, key: &str, value: Value) -> Result<Config, String> {
    if config.read_only() { return Err(config.read_only_message()); }
    if let Some(part) = crate::sync_settings::part(key) {
        let enabled = value.as_bool().ok_or_else(|| "expected a boolean".to_owned())?;
        let mut next = config.clone();
        next.sync.parts = crate::sync::Part::ALL.into_iter().filter(|p| if *p == part { enabled } else { config.sync.parts.contains(p) }).collect();
        return Ok(next);
    }
    if let Some(result) = crate::config_changes::section(config, key, &value) { return result; }
    let mut root = Value::try_from(config).map_err(|e| e.to_string())?;
    let mut at = &mut root;
    for part in key.split('.') {
        at = at.as_table_mut().ok_or_else(|| format!("{key} is not a table path"))?.entry(part).or_insert_with(|| Value::Table(Default::default()));
    }
    *at = value;
    let mut next: Config = root.try_into().map_err(|e: toml::de::Error| e.message().to_owned())?;
    next.layers.clone_from(&config.layers);
    next.included.clone_from(&config.included);
    next.version = config.version;
    Ok(next)
}

pub fn is_font_weight(key: &str) -> bool {
    matches!(key, "terminal.font-weight" | "terminal.font-weight-bold")
}

pub(super) fn number_text(v: f64) -> String {
    let rounded = (v * 100.0).round() / 100.0;
    if rounded.fract() == 0.0 {
        format!("{}", rounded as i64)
    } else {
        format!("{rounded}")
    }
}
