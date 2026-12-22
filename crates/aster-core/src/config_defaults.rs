use crate::config::{Config, Terminal};
use toml::{Table, Value};

pub fn apply_os_defaults(terminal: &mut Terminal) {
    if cfg!(windows) {
        terminal.font = "Cascadia Mono".into();
    }
}

#[cfg(test)]
pub(crate) fn os_default_keys() -> &'static [&'static str] {
    if cfg!(windows) { &["terminal.font"] } else { &[] }
}

pub fn overrides(config: &Config) -> Result<Table, toml::ser::Error> {
    if let Some(layers) = &config.layers { return layers.document(config); }
    let mut settings = Table::try_from(config)?;
    let mut defaults = Table::try_from(Config::default())?;
    if !config.included.is_empty() {
        for file in &config.included {
            crate::config::merge_tables(&mut defaults, &file.table);
        }
        if let Ok(normalized) = Value::Table(defaults.clone()).try_into::<Config>().and_then(|base| Table::try_from(base).map_err(serde::de::Error::custom)) {
            defaults = normalized;
        }
        keep_cleared_lists(&mut settings, &defaults);
    }
    without_defaults(&mut settings, &defaults);
    Ok(settings)
}

fn keep_cleared_lists(settings: &mut Table, inherited: &Table) {
    for (key, value) in inherited.iter().filter(|(key, _)| *key != "hotkeys") {
        match (settings.get_mut(key), value) {
            (None, Value::Array(list)) if !list.is_empty() => { settings.insert(key.clone(), Value::Array(Vec::new())); }
            (Some(Value::Table(settings)), Value::Table(inherited)) => keep_cleared_lists(settings, inherited),
            _ => {}
        }
    }
}

fn without_defaults(settings: &mut Table, defaults: &Table) {
    settings.retain(|key, setting| {
        let Some(default) = defaults.get(key) else { return true };
        match (setting, default) {
            (Value::Table(settings), Value::Table(defaults)) => {
                without_defaults(settings, defaults);
                !settings.is_empty()
            }
            (setting, default) => setting != default,
        }
    });
}
