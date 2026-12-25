use crate::config::{merge_tables, Config};
use std::collections::BTreeSet;
use toml::{Table, Value};

pub const SYSTEM: &str = if cfg!(windows) { "windows" } else { "linux" };

#[derive(Clone, Debug, PartialEq)]
pub struct Layers {
    main: Table,
    active: Table,
    initial: Table,
}

fn lookup<'a>(table: &'a Table, path: &[String]) -> Option<&'a Value> {
    let (key, rest) = path.split_first()?;
    rest.iter().try_fold(table.get(key)?, |value, key| value.get(key))
}

fn edit(table: &mut Table, path: &[String], value: Option<&Value>) {
    let Some((key, rest)) = path.split_first() else { return };
    if rest.is_empty() {
        if let Some(value) = value { table.insert(key.clone(), value.clone()); } else { table.remove(key); }
    } else {
        if value.is_none() && !table.contains_key(key) { return; }
        let entry = table.entry(key.clone()).or_insert_with(|| Value::Table(Table::new()));
        if let Some(child) = entry.as_table_mut() {
            edit(child, rest, value);
            if value.is_none() && child.is_empty() { table.remove(key); }
        }
    }
}

fn carried(source: Option<&Value>, before: Option<&Value>, after: &Value) -> Value {
    match (source, before, after) {
        (Some(Value::Table(source)), Some(Value::Table(before)), Value::Table(after)) => {
            let mut next = source.clone();
            next.retain(|key, _| after.contains_key(key) || !before.contains_key(key));
            for (key, value) in after.iter().filter(|(key, value)| before.get(*key) != Some(*value)) {
                next.insert(key.clone(), carried(source.get(key), before.get(key), value));
            }
            Value::Table(next)
        }
        (Some(Value::Array(source)), Some(Value::Array(before)), Value::Array(after)) if source.len() == before.len() => {
            let same_length = before.len() == after.len();
            Value::Array(after.iter().enumerate().map(|(index, item)| match origin(before, item, same_length.then_some(index)) {
                Some(index) => carried(source.get(index), before.get(index), item),
                None => item.clone(),
            }).collect())
        }
        _ => after.clone(),
    }
}

pub(crate) fn origin(before: &[Value], item: &Value, place: Option<usize>) -> Option<usize> {
    fn named<'a>(item: &'a Value, field: &str) -> Option<&'a str> { item.get(field)?.as_str().filter(|name| !name.is_empty()) }
    if let Some(id) = named(item, "id") { return before.iter().position(|old| named(old, "id") == Some(id)); }
    named(item, "name").and_then(|name| before.iter().position(|old| named(old, "name") == Some(name)))
        .or_else(|| before.iter().position(|old| old == item)).or(place)
}

fn changes(before: &Table, after: &Table, path: &mut Vec<String>, out: &mut Vec<(Vec<String>, Option<Value>)>) {
    for key in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
        let old = before.get(key);
        let new = after.get(key);
        if old == new { continue; }
        path.push(key.clone());
        match (old, new) {
            (Some(Value::Table(_)), None) if path.len() == 2 && path[0] == "snippets" => out.push((path.clone(), None)),
            (Some(Value::Table(a)), Some(Value::Table(b))) => changes(a, b, path, out),
            (None, Some(Value::Table(b))) if !b.is_empty() => changes(&Table::new(), b, path, out),
            (Some(Value::Table(a)), None) => changes(a, &Table::new(), path, out),
            _ => out.push((path.clone(), new.cloned())),
        }
        path.pop();
    }
}

fn migrate_table(table: Table, from: u32) -> Table {
    let Value::Table(mut table) = crate::config_schema::migrate(Value::Table(table), from) else { unreachable!() };
    table.remove("version");
    table
}

pub fn normalize(mut document: Table, from: u32) -> Table {
    if from > crate::config_schema::CURRENT { return document; }
    for name in ["windows", "linux"] {
        if let Some(Value::Table(layer)) = document.get_mut(name) { *layer = migrate_table(std::mem::take(layer), from); }
    }
    let mut result = migrate_table(document, from);
    result.insert("version".into(), Value::Integer(crate::config_schema::CURRENT.into()));
    result
}

pub fn apply(table: &mut Table, system: &str) -> Result<Table, String> {
    let mut active = Table::new();
    for name in ["windows", "linux"] {
        if let Some(value) = table.remove(name) {
            let Value::Table(layer) = value else { return Err(crate::i18n::tf("Expected a table for [{name}]", &[("name", name)])) };
            if name == system { active = layer; }
        }
    }
    active.remove("version");
    merge_tables(table, &active);
    Ok(active)
}

impl Config {
    pub(crate) fn defined_below(&self, path: &[String]) -> bool {
        let has = |table: &Table| lookup(table, path).is_some();
        self.included.iter().any(|file| has(&file.table) || file.table.get(SYSTEM).and_then(Value::as_table).is_some_and(has))
            || self.layers.as_ref().is_some_and(|layers| has(&layers.active) && has(&layers.main))
    }

    pub(crate) fn keeps_profile_defaults(&self) -> bool {
        if self.layers.is_none() && self.included.is_empty() { return true; }
        let filled = |config: &Config| config.profile_defaults.iter().filter(|(_, defaults)| **defaults != Default::default())
            .map(|(kind, defaults)| (kind.clone(), defaults.clone())).collect::<Vec<_>>();
        Config::parse_with(&self.to_text(), self.included.clone()).is_ok_and(|saved| filled(&saved) == filled(self))
    }

    pub(crate) fn prepare_snippet_removal(&mut self, name: &str, rename: Option<&str>) -> bool {
        let path = ["snippets".to_owned(), name.to_owned()];
        if self.defined_below(&path) { return false; }
        let Some(layers) = self.layers.as_mut() else { return true };
        if lookup(&layers.active, &path).is_none() { return true; }
        if let Some(new) = rename {
            let layers = std::sync::Arc::make_mut(layers);
            let Some(main) = layers.main.get_mut(SYSTEM).and_then(Value::as_table_mut) else { return false };
            for table in [main, &mut layers.active, &mut layers.initial] {
                let Some(entries) = table.get_mut("snippets").and_then(Value::as_table_mut) else { continue };
                if let Some(entry) = entries.remove(name) { entries.insert(new.into(), entry); }
            }
        }
        true
    }
}

impl Layers {
    pub fn new(mut main: Table, active: Table, config: &Config) -> Result<Self, String> {
        main.remove("version");
        Ok(Self { main, active, initial: Table::try_from(config).map_err(|e| e.to_string())? })
    }

    pub fn overrides(&self, key: &str) -> bool {
        let mut keys = key.split('.');
        keys.next().and_then(|first| self.active.get(first)).and_then(|top| keys.try_fold(top, |node, key| node.get(key))).is_some()
    }

    pub fn document(&self, config: &Config) -> Result<Table, toml::ser::Error> {
        let edited = Table::try_from(config)?;
        let defaults = Table::try_from(Config::default())?;
        let mut delta = Vec::new();
        changes(&self.initial, &edited, &mut Vec::new(), &mut delta);
        let mut main = self.main.clone();
        for (path, value) in delta {
            let before = lookup(&self.initial, &path);
            let active = lookup(&self.active, &path);
            let below = config.defined_below(&path);
            let value = match value {
                None if below && path[0] != "hotkeys" && before.is_some_and(Value::is_array) => Some(Value::Array(Vec::new())),
                Some(value) if active.is_none() && !below && lookup(&defaults, &path) == Some(&value) => None,
                value => value.map(|value| carried(active.or_else(|| lookup(&self.main, &path)), before, &value)),
            };
            if active.is_some() {
                let layer = main.entry(SYSTEM).or_insert_with(|| Value::Table(Table::new()));
                if let Some(layer) = layer.as_table_mut() { edit(layer, &path, value.as_ref()); }
            } else {
                edit(&mut main, &path, value.as_ref());
            }
        }
        Ok(main)
    }
}

#[cfg(test)]
#[path = "../test/config_layers.rs"]
mod tests;
