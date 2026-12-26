use toml::{Table, Value};
use toml_edit::{ArrayOfTables, Decor, DocumentMut, Item, RawString, TableLike};

#[derive(Default)]
struct Detached(Vec<(isize, String)>);

pub fn keep_comments(source: &str, text: &str) -> Option<String> {
    let target: Table = toml::from_str(text).ok()?;
    let source = source.replace("\r\n", "\n");
    let before: Table = toml::from_str(&source).ok()?;
    let mut document: DocumentMut = source.parse().ok()?;
    let mut detached = Detached::default();
    update(document.as_table_mut(), isize::MIN, &before, &target, &mut detached)?;
    detached.attach(&mut document);
    let result = document.to_string();
    (toml::from_str::<Table>(&result).ok()? == target).then_some(result)
}

impl Detached {
    fn remove(&mut self, table: &mut dyn TableLike, position: isize, key: &str) {
        let own = table.key(key).map(|key| apart(key.leaf_decor())).unwrap_or_default();
        let next = table.iter().skip_while(|(name, _)| *name != key).skip(1).find(|(_, item)| item.is_value() || item.as_table().is_some_and(toml_edit::Table::is_dotted)).map(|(name, _)| name.to_owned());
        match table.remove(key) {
            Some(Item::Value(_)) if !own.is_empty() => if !next.is_some_and(|next| lead(table, &next, &own)) { self.0.push((position, own)); },
            Some(item) => self.headers(&item, position),
            None => {}
        }
    }

    fn headers(&mut self, item: &Item, position: isize) {
        match item {
            Item::Table(table) => self.header(table, position),
            Item::ArrayOfTables(tables) => tables.iter().for_each(|table| self.header(table, position)),
            _ => {}
        }
    }

    fn header(&mut self, table: &toml_edit::Table, position: isize) {
        let position = table.position().unwrap_or(position);
        if !table.is_implicit() && !table.is_dotted() { self.0.push((position, apart(table.decor()))); }
        for (key, item) in table.iter() {
            if item.is_value() && table.is_dotted() { self.0.extend(table.key(key).map(|key| (position, apart(key.leaf_decor())))); }
            self.headers(item, position);
        }
    }

    fn attach(mut self, document: &mut DocumentMut) {
        self.0.retain(|(_, text)| !text.is_empty());
        self.0.sort_by_key(|(position, _)| *position);
        for (position, text) in self.0.iter().rev() {
            let mut next: Option<isize> = None;
            each_table(document.as_table_mut(), &mut |table| next = next.into_iter().chain(table.position().filter(|found| found > position)).min());
            if next.is_some() {
                each_table(document.as_table_mut(), &mut |table| if table.position() == next { prepend(table.decor_mut(), text); });
            } else {
                let trailing = joined(text, document.trailing().as_str().unwrap_or_default());
                document.set_trailing(trailing.strip_suffix("\n\n").map_or(trailing.clone(), |text| format!("{text}\n")));
            }
        }
    }
}

fn each_table(table: &mut toml_edit::Table, visit: &mut impl FnMut(&mut toml_edit::Table)) {
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(table) => {
                if !table.is_implicit() && !table.is_dotted() { visit(table); }
                each_table(table, visit);
            }
            Item::ArrayOfTables(tables) => tables.iter_mut().for_each(|table| {
                visit(table);
                each_table(table, visit);
            }),
            _ => {}
        }
    }
}

fn apart(decor: &Decor) -> String {
    let text = decor.prefix().and_then(RawString::as_str).unwrap_or_default();
    let mut end = 0;
    let mut length = 0;
    for line in text.split_inclusive('\n') {
        length += line.len();
        if line.ends_with('\n') && line.trim().is_empty() { end = length; }
    }
    if text[..end].contains('#') { text[..end].to_owned() } else { String::new() }
}

fn lead(table: &mut dyn TableLike, key: &str, text: &str) -> bool {
    if let Some(Item::Table(inner)) = table.get_mut(key) {
        let first = inner.is_dotted().then(|| inner.iter().next().map(|(name, _)| name.to_owned())).flatten();
        return first.is_some_and(|first| lead(inner, &first, text));
    }
    table.key_mut(key).map(|mut key| prepend(key.leaf_decor_mut(), text)).is_some()
}

fn joined(text: &str, rest: &str) -> String { format!("{text}{}", rest.strip_prefix('\n').unwrap_or(rest)) }

fn prepend(decor: &mut Decor, text: &str) {
    let prefix = joined(text, decor.prefix().and_then(RawString::as_str).unwrap_or_default());
    decor.set_prefix(prefix);
}

fn update(table: &mut dyn TableLike, position: isize, before: &Table, target: &Table, detached: &mut Detached) -> Option<()> {
    for key in before.keys().filter(|key| !target.contains_key(*key)) { detached.remove(table, position, key); }
    for (key, value) in target.iter().filter(|(key, value)| before.get(*key) != Some(*value)) {
        match (table.get_mut(key), before.get(key), value) {
            (Some(item), Some(Value::Table(before)), Value::Table(value)) => {
                let position = item.as_table().and_then(toml_edit::Table::position).unwrap_or(position);
                update(item.as_table_like_mut()?, position, before, value, detached)?;
            }
            (Some(Item::ArrayOfTables(tables)), Some(Value::Array(before)), Value::Array(items)) if !items.is_empty() => *tables = entries(tables, position, before, items, detached)?,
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

fn entries(tables: &ArrayOfTables, position: isize, before: &[Value], items: &[Value], detached: &mut Detached) -> Option<ArrayOfTables> {
    let same_length = before.len() == items.len();
    let origins: Vec<_> = items.iter().enumerate().map(|(index, item)| crate::config_layers::origin(before, item, same_length.then_some(index))).collect();
    for (index, table) in tables.iter().enumerate() {
        if !origins.contains(&Some(index)) { detached.header(table, position); }
    }
    let mut result = ArrayOfTables::new();
    for (item, origin) in items.iter().zip(&origins) {
        let mut entry = toml_edit::Table::new();
        let mut previous = &Table::new();
        if let Some(index) = *origin {
            entry = tables.get(index)?.clone();
            previous = before.get(index)?.as_table()?;
        }
        let position = entry.position().unwrap_or(position);
        update(&mut entry, position, previous, item.as_table()?, detached)?;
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
