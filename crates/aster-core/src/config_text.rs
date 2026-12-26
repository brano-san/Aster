use toml::{Table, Value};
use toml_edit::{ArrayOfTables, DocumentMut, Item, TableLike};

pub fn keep_comments(source: &str, text: &str) -> Option<String> {
    let target: Table = toml::from_str(text).ok()?;
    let source = source.replace("\r\n", "\n");
    let before: Table = toml::from_str(&source).ok()?;
    let mut document: DocumentMut = source.parse().ok()?;
    update(document.as_table_mut(), &before, &target)?;
    let result = document.to_string();
    (toml::from_str::<Table>(&result).ok()? == target).then_some(result)
}

fn update(table: &mut dyn TableLike, before: &Table, target: &Table) -> Option<()> {
    for key in before.keys().filter(|key| !target.contains_key(*key)) { table.remove(key); }
    for (key, value) in target.iter().filter(|(key, value)| before.get(*key) != Some(*value)) {
        match (table.get_mut(key), before.get(key), value) {
            (Some(item), Some(Value::Table(before)), Value::Table(value)) => update(item.as_table_like_mut()?, before, value)?,
            (Some(Item::ArrayOfTables(tables)), Some(Value::Array(before)), Value::Array(items)) if !items.is_empty() => *tables = entries(tables, before, items)?,
            (Some(Item::Value(old)), _, _) => {
                let mut new = fresh(key, value)?.into_value().ok()?;
                new.decor_mut().clone_from(old.decor());
                *old = new;
            }
            _ => { table.insert(key, fresh(key, value)?); }
        }
    }
    Some(())
}

fn entries(tables: &ArrayOfTables, before: &[Value], items: &[Value]) -> Option<ArrayOfTables> {
    let same_length = before.len() == items.len();
    let origins: Vec<_> = items.iter().enumerate().map(|(index, item)| crate::config_layers::origin(before, item, same_length.then_some(index))).collect();
    let mut result = ArrayOfTables::new();
    for (item, origin) in items.iter().zip(&origins) {
        let mut entry = toml_edit::Table::new();
        let mut previous = &Table::new();
        if let Some(index) = *origin {
            entry = tables.get(index)?.clone();
            previous = before.get(index)?.as_table()?;
        }
        update(&mut entry, previous, item.as_table()?)?;
        result.push(entry);
    }
    if !origins.iter().flatten().is_sorted() { result.iter_mut().for_each(|table| detach(table, false)); }
    Some(result)
}

fn fresh(key: &str, value: &Value) -> Option<Item> {
    let text = toml::to_string_pretty(&Table::from_iter([(key.to_owned(), value.clone())])).ok()?;
    let mut item = text.parse::<DocumentMut>().ok()?.remove(key)?;
    match &mut item {
        Item::Table(table) => detach(table, true),
        Item::ArrayOfTables(tables) => tables.iter_mut().for_each(|table| detach(table, true)),
        _ => {}
    }
    Some(item)
}

fn detach(table: &mut toml_edit::Table, plain: bool) {
    table.set_position(None);
    if plain { table.decor_mut().clear(); }
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(table) => detach(table, plain),
            Item::ArrayOfTables(tables) => tables.iter_mut().for_each(|table| detach(table, plain)),
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "../test/config_text.rs"]
mod tests;
