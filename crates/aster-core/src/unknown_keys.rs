use crate::config::Config;
use std::cell::LazyCell;
use std::collections::HashSet;
use toml::{Table, Value};

pub(crate) fn find(text: &str) -> Vec<String> {
    let Ok(document) = toml::from_str::<Table>(text) else { return Vec::new() };
    let Some(from) = crate::config_schema::version(&Value::Table(document.clone())).filter(|&from| from <= crate::config_schema::CURRENT) else { return Vec::new() };
    let mut main = crate::config_layers::normalize(document, from);
    main.remove("version");
    let (mut found, mut known) = (Vec::new(), HashSet::new());
    let layers = ["windows", "linux"].map(|system| (Some(system), main.remove(system)));
    for (system, layer) in [(None, Some(Value::Table(main)))].into_iter().chain(layers) {
        let Some(Value::Table(layer)) = layer else { continue };
        let written = decoded(&layer).and_then(|config| Table::try_from(config).ok());
        search(&layer, written.as_ref(), &mut system.map(|system| (system.to_owned(), system.to_owned())).into_iter().collect(), &|table| decoded(&table).is_some(), &mut known, &mut found);
    }
    found
}

fn decoded(document: &Table) -> Option<Config> {
    Value::Table(document.clone()).try_into().ok()
}

fn single(key: &str, value: Value) -> Table {
    Table::from_iter([(key.to_owned(), value)])
}

fn search(table: &Table, written: Option<&Table>, path: &mut Vec<(String, String)>, accepts: &dyn Fn(Table) -> bool, known: &mut HashSet<Vec<String>>, found: &mut Vec<String>) {
    for (key, value) in table {
        let stored = written.and_then(|table| table.get(key));
        let siblings = LazyCell::new(|| if accepts(single(key, value.clone())) { Table::new() } else { table.clone() });
        let accepts = |value: Value| {
            let mut document = Table::clone(&siblings);
            document.insert(key.clone(), value);
            accepts(document)
        };
        path.push((key.clone(), key.clone()));
        let place = || path.iter().map(|(_, place)| place.clone()).collect::<Vec<_>>();
        if stored.is_none() && !known.contains(&place()) && samples().into_iter().all(accepts) {
            found.push(path.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join("."));
        } else {
            if stored.is_none() { known.insert(place()); }
            match value {
                Value::Table(fields) => search(fields, stored.and_then(Value::as_table), path, &|fields| accepts(Value::Table(fields)), known, found),
                Value::Array(items) => for (index, item) in items.iter().enumerate() {
                    let Value::Table(fields) = item else { continue };
                    let name = ["name", "id"].iter().find_map(|field| fields.get(*field)?.as_str()).filter(|name| !name.is_empty());
                    path.push((name.map_or_else(|| (index + 1).to_string(), str::to_owned), String::new()));
                    search(fields, None, path, &|fields| accepts(Value::Array(vec![Value::Table(fields)])), known, found);
                    path.pop();
                },
                _ => {}
            }
        }
        path.pop();
    }
}

fn samples() -> [Value; 5] {
    [Value::Boolean(true), Value::Integer(-1), Value::String("\u{1}".into()), Value::Array(vec![Value::Boolean(true)]), Value::Table(single("\u{1}", Value::Array(vec![Value::Boolean(true)])))]
}

#[cfg(test)]
#[path = "../test/unknown_keys.rs"]
mod tests;
