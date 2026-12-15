use aster_core::config::CustomScheme;
use aster_core::keymap::{Action, Chord};
use aster_core::profile::Profile;
use aster_core::terminal_import::{default_scheme, Change, Preview, Reply, Request};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};

const ANSI: [&str; 8] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];

pub fn read<P: aster_platform::Platform>(request: Request) -> Result<Reply, String> {
    let path = match request {
        Request::Discover => {
            let paths = if cfg!(windows) { std::env::var_os("LOCALAPPDATA").map(PathBuf::from).map(|p| discover(&p)).unwrap_or_default() } else { Vec::new() };
            return Ok(Reply::Sources(paths));
        }
        Request::Browse(dir) => dir.or_else(P::home_dir).ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound).to_string())?,
        Request::Open(path) => path,
    };
    let meta = path.metadata().map_err(|e| e.to_string())?;
    if meta.is_dir() {
        let (dir, entries) = crate::remote::key_files(Some(path), None).map_err(|e| e.to_string())?;
        return Ok(Reply::Directory(dir, entries));
    }
    const LIMIT: u64 = 4 * 1024 * 1024;
    if !meta.is_file() || meta.len() > LIMIT { return Err(aster_core::terminal_import::file_error()); }
    let mut text = String::new();
    std::fs::File::open(&path).and_then(|f| f.take(LIMIT + 1).read_to_string(&mut text)).map_err(|e| e.to_string())?;
    if text.len() as u64 > LIMIT { return Err(aster_core::terminal_import::file_error()); }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let package = path.parent().filter(|dir| dir.ends_with("LocalState")).and_then(Path::parent)
        .and_then(Path::file_name).and_then(|s| s.to_str()).and_then(|s| s.split('_').next()).and_then(|s| s.rsplit('.').next());
    parse(package.unwrap_or(stem), &text).map(Reply::Preview)
}

fn discover(root: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = std::fs::read_dir(root.join("Packages")).into_iter().flatten().filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().to_ascii_lowercase().contains("terminal"))
        .map(|e| e.path().join("LocalState/settings.json")).filter(|p| p.is_file()).collect();
    paths.sort();
    paths
}

fn json_source(text: &str) -> Result<String, String> {
    let mut bytes = text.as_bytes().to_vec();
    let mut i = 0;
    let mut quoted = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if quoted => { i += 2; continue; }
            b'"' => quoted = !quoted,
            b'/' if !quoted && bytes.get(i+1) == Some(&b'/') => {
                while i < bytes.len() && !matches!(bytes[i], b'\n' | b'\r') { bytes[i] = b' '; i += 1; }
                continue;
            }
            b'/' if !quoted && bytes.get(i+1) == Some(&b'*') => {
                let end = bytes[i+2..].windows(2).position(|w| w == b"*/").ok_or_else(aster_core::terminal_import::format_error)? + i + 4;
                for byte in &mut bytes[i..end] { if !matches!(*byte, b'\n' | b'\r') { *byte = b' '; } }
                i = end;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    i = 0;
    quoted = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if quoted => { i += 2; continue; }
            b'"' => quoted = !quoted,
            b',' if !quoted && bytes[i+1..].iter().find(|c| !c.is_ascii_whitespace()).is_some_and(|c| matches!(c, b'}' | b']')) => bytes[i] = b' ',
            _ => {}
        }
        i += 1;
    }
    Ok(String::from_utf8(bytes).unwrap())
}

fn parse(name: &str, text: &str) -> Result<Preview, String> {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let mut preview = Preview::default();
    if text.starts_with(['/', '{']) {
        let root: Value = serde_json::from_str(&json_source(text)?).map_err(|e| e.to_string())?;
        if !["profiles","schemes","actions","keybindings"].iter().any(|k| root.get(k).is_some()) { return Err(aster_core::terminal_import::format_error()); }
        parse_json(&mut preview, &root)?;
        let source = root["product"].as_str().or_else(|| root["source"].as_str()).unwrap_or(name);
        aster_core::terminal_import::normalize_scheme_names(&mut preview, source);
    } else {
        let document: toml::Table = toml::from_str(text).map_err(|e| e.message().to_owned())?;
        if !["font","colors","window","terminal","keyboard"].iter().any(|k| document.contains_key(*k)) { return Err(aster_core::terminal_import::format_error()); }
        let root = serde_json::to_value(document).map_err(|e| e.to_string())?;
        parse_toml(&mut preview, name, &root);
        if let Some(source) = root["product"].as_str().or_else(|| root["source"].as_str()) {
            aster_core::terminal_import::normalize_scheme_names(&mut preview, source);
        }
    }
    preview.skipped.sort();
    preview.skipped.dedup();
    Ok(preview)
}

fn unknown(p: &mut Preview, path: &str, v: &Value, known: &[&str]) {
    if let Some(fields) = v.as_object() {
        p.skipped.extend(fields.keys().filter(|k| !known.contains(&k.as_str())).map(|k| if path.is_empty() { k.clone() } else { format!("{path}.{k}") }));
    } else if !v.is_null() && !path.is_empty() { p.skipped.push(path.into()); }
}

fn array<'a>(p: &mut Preview, path: &str, v: &'a Value) -> &'a [Value] {
    if !v.is_null() && !v.is_array() { p.skipped.push(path.into()); }
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn words(commandline: &str) -> Result<(Vec<String>, usize), String> {
    let mut buffers = 0usize;
    let mut chars = commandline.chars().peekable();
    let mut result = Vec::new();
    while chars.peek().is_some() {
        while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
        if chars.peek().is_none() { break; }
        let mut word = String::new();
        let mut quoted = false;
        while chars.peek().is_some() && (quoted || !matches!(chars.peek(), Some(' ' | '\t'))) {
            let mut slashes = 0usize;
            while chars.next_if_eq(&'\\').is_some() { slashes += 1; }
            if chars.next_if_eq(&'"').is_some() {
                word.extend(std::iter::repeat_n('\\', slashes/2));
                if !slashes.is_multiple_of(2) || quoted && chars.next_if_eq(&'"').is_some() { word.push('"'); }
                else { quoted = !quoted; }
            } else {
                word.extend(std::iter::repeat_n('\\', slashes));
                if chars.peek().is_some_and(|c| quoted || !matches!(c, ' ' | '\t')) { word.push(chars.next().unwrap()); }
            }
        }
        buffers = buffers.checked_add(word.capacity()).ok_or_else(profile_limit)?;
        if result.len() == result.capacity() {
            let available = PROFILE_BUDGET.saturating_sub(buffers) / size_of::<String>();
            if result.len() >= available { return Err(profile_limit()); }
            result.reserve_exact(result.len().max(4).min(available - result.len()));
        }
        if buffers + result.capacity() * size_of::<String>() > PROFILE_BUDGET { return Err(profile_limit()); }
        result.push(word);
    }
    let bytes = buffers + result.capacity() * size_of::<String>();
    Ok((result, bytes))
}

fn string(v: &Value, key: &str) -> Option<String> { v.get(key)?.as_str().filter(|s| !s.trim().is_empty()).map(str::to_owned) }

fn font(p: &mut Preview, font: &Value, path: &str, origin: &str, json: bool) {
    if font.is_null() { return; }
    let family = if json {
        unknown(p, path, font, &["face","size"]);
        string(font, "face")
    } else {
        unknown(p, path, font, &["normal","size"]);
        unknown(p, &format!("{path}.normal"), &font["normal"], &["family"]);
        string(&font["normal"], "family")
    };
    if let Some(face) = family { p.add(Change::Font(face), origin); }
    if let Some(size) = font.get("size") {
        if let Some(n) = size.as_f64().filter(|v| (6.0..=48.0).contains(v)) { p.add(Change::Size(n as f32), origin); }
        else { p.skipped.push(format!("{path}.size")); }
    }
}

fn color(v: &Value) -> Option<String> {
    let hex = v.as_str()?;
    let hex = hex.strip_prefix("0x").map_or_else(|| hex.to_owned(), |s| format!("#{s}"));
    let c = aster_vt::schemes::parse_hex(&hex)?;
    Some(format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b))
}

fn read_color(p: &mut Preview, path: &str, v: &Value, key: &str) -> Option<String> {
    let value = v.get(key)?;
    let result = color(value);
    if result.is_none() { p.skipped.push(format!("{path}.{key}")); }
    result
}

fn primary(p: &mut Preview, path: &str, v: &Value, scheme: &mut CustomScheme) {
    if let Some(c) = read_color(p, path, v, "foreground") { scheme.foreground = c; }
    if let Some(c) = read_color(p, path, v, "background") { scheme.background = c; }
}

fn action(v: &Value) -> Option<Action> {
    let name = v.as_str().or_else(|| v["action"].as_str())?.to_ascii_lowercase();
    Some(match name.as_str() {
        "newtab" | "createnewtab" => Action::NewTab,
        "createnewwindow" | "spawnnewinstance" => Action::NewWindow,
        "closetab" => Action::CloseTab, "closepane" => Action::ClosePane,
        "splitpane" => match v.get("split").and_then(Value::as_str).unwrap_or("right") {
            "right" | "vertical" | "auto" => Action::SplitRight, "down" | "horizontal" => Action::SplitBottom,
            "left" => Action::SplitLeft, "up" => Action::SplitTop, _ => return None,
        },
        "copy" => Action::Copy, "paste" => Action::Paste, "find" | "searchforward" | "searchbackward" => Action::Search,
        "nexttab" | "selectnexttab" => Action::NextTab, "prevtab" | "selectprevioustab" => Action::PreviousTab,
        "increasefontsize" => Action::ZoomIn, "decreasefontsize" => Action::ZoomOut, "resetfontsize" => Action::ResetZoom,
        "adjustfontsize" => match v["delta"].as_i64()?.cmp(&0) { std::cmp::Ordering::Greater => Action::ZoomIn, std::cmp::Ordering::Less => Action::ZoomOut, _ => return None },
        _ => return None,
    })
}

fn bind(p: &mut Preview, path: &str, command: Option<Action>, key: &str) {
    let parsed = Chord::parse(key);
    if let (Some(action), Some(chord)) = (command, parsed.filter(|c| c.key != aster_core::input::Key::ModifiersOnly)) {
        p.add(Change::Binding(action, chord.to_string()), "");
    } else { p.skipped.push(path.into()); }
}

fn expand_variables(mut text: &str, env: &std::collections::BTreeMap<String, String>, skipped: &mut Vec<String>, remaining: &mut usize) -> Result<String, String> {
    let mut result = String::new();
    while let Some((before, tail)) = text.split_once('%') {
        let Some((name, rest)) = tail.split_once('%') else { break };
        result.push_str(before);
        if let Some(value) = env.get(&name.to_uppercase()) {
            *remaining = remaining.checked_sub(value.len()).ok_or_else(aster_core::terminal_import::file_error)?;
            result.push_str(value);
        } else {
            let literal = format!("%{name}%");
            result.push_str(&literal);
            if !name.is_empty() { skipped.push(literal); }
        }
        text = rest;
    }
    result.push_str(text);
    Ok(result)
}

const PROFILE_BUDGET: usize = 16 << 20;

fn profile_limit() -> String {
    aster_core::i18n::tf("File exceeds {limit} MiB", &[("limit", "16")])
}

struct Fields<'a> {
    env: std::collections::BTreeMap<String, String>,
    defaults: &'a Value,
    variables: usize,
    remaining: usize,
}

impl Fields<'_> {
    fn charge(&mut self, size: usize) -> Result<(), String> {
        self.remaining = self.remaining.checked_sub(size).ok_or_else(profile_limit)?;
        Ok(())
    }

    fn value<T: Clone>(&mut self, local: &Value, key: &str, skipped: &mut Vec<String>, cache: &mut Option<(T, usize, usize)>,
        parse: impl FnOnce(String) -> Result<(T, usize), String>) -> Result<Option<T>, String> {
        let field = |v: &Value| v.get(key).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
        let inherited = !field(local);
        if inherited {
            if let Some((value, bytes, variables)) = cache.as_ref() {
                self.charge(*bytes)?;
                self.variables = self.variables.checked_sub(*variables).ok_or_else(aster_core::terminal_import::file_error)?;
                return Ok(Some(value.clone()));
            }
            if !field(self.defaults) { return Ok(None); }
        }
        let source = if inherited { self.defaults } else { local };
        let raw = source[key].as_str().unwrap();
        let before = self.variables;
        let expanded = if key == "colorScheme" { raw.to_owned() } else { expand_variables(raw, &self.env, skipped, &mut self.variables)? };
        let (value, bytes) = parse(expanded)?;
        self.charge(bytes)?;
        if inherited {
            self.charge(bytes)?;
            *cache = Some((value.clone(), bytes, before - self.variables));
        }
        Ok(Some(value))
    }
}

fn plain_field(value: String) -> Result<(String, usize), String> {
    let len = value.capacity();
    Ok((value, len))
}

fn parse_json(p: &mut Preview, root: &Value) -> Result<(), String> {
    let env = std::env::vars_os().filter_map(|(name, value)| Some((name.to_str()?.to_uppercase(), value.into_string().ok()?))).collect();
    unknown(p, "", root, &["profiles","schemes","actions","keybindings","product","source"]);
    let profiles = &root["profiles"];
    unknown(p, "profiles", profiles, &["list","defaults"]);
    let defaults = &profiles["defaults"];
    let mut fields = Fields { env, defaults, variables: 4 << 20, remaining: PROFILE_BUDGET };
    let (mut commands, mut folders, mut icons, mut schemes) = (None, None, None, None);
    unknown(p, "profiles.defaults", defaults, &["font","commandline","startingDirectory","icon","colorScheme","hidden"]);
    font(p, &defaults["font"], "profiles.defaults.font", "", true);
    for (i, v) in array(p, "profiles.list", &profiles["list"]).iter().enumerate() {
        let path = format!("profiles.list[{i}]");
        unknown(p, &path, v, &["name","commandline","startingDirectory","icon","colorScheme","font","hidden"]);
        let Some(name) = string(v, "name") else { p.skipped.push(path); continue };
        font(p, &v["font"], &format!("{path}.font"), &name, true);
        fields.charge(name.len() + std::mem::size_of::<Profile>() + std::mem::size_of::<aster_core::terminal_import::Entry>())?;
        let words = fields.value(v, "commandline", &mut p.skipped, &mut commands, |s| words(&s))?.unwrap_or_default();
        let mut words = words.into_iter();
        let Some(command) = words.next().filter(|cmd| !cmd.is_empty()) else { p.skipped.push(path); continue };
        let cwd = fields.value(v, "startingDirectory", &mut p.skipped, &mut folders, plain_field)?;
        let icon = fields.value(v, "icon", &mut p.skipped, &mut icons, plain_field)?;
        let scheme = fields.value(v, "colorScheme", &mut p.skipped, &mut schemes, plain_field)?;
        p.add(Change::Profile(Box::new(Profile { name, command, args: words.collect(), cwd,
            icon, scheme, hidden: v.get("hidden").or(defaults.get("hidden")).and_then(Value::as_bool).unwrap_or(false), ..Default::default() })), "");
    }
    let names = ["black","red","green","yellow","blue","purple","cyan","white","brightBlack","brightRed","brightGreen","brightYellow","brightBlue","brightPurple","brightCyan","brightWhite"];
    for (i, v) in array(p, "schemes", &root["schemes"]).iter().enumerate() {
        let path = format!("schemes[{i}]");
        let Some(name) = string(v,"name") else { p.skipped.push(path); continue };
        let mut scheme = default_scheme(&name);
        let mut known = names.to_vec();
        known.extend(["name","foreground","background","cursorColor","selectionBackground"]);
        unknown(p, &path, v, &known);
        primary(p,&path,v,&mut scheme);
        if let Some(c) = read_color(p,&path,v,"cursorColor") { scheme.cursor = Some(c); }
        scheme.selection = read_color(p,&path,v,"selectionBackground");
        for (i,key) in names.iter().enumerate() { if let Some(c) = read_color(p,&path,v,key) { scheme.colors[i] = c; } }
        p.add(Change::Scheme(scheme), "");
    }
    let mut ids = std::collections::BTreeMap::new();
    for v in root["actions"].as_array().into_iter().flatten() {
        if let Some(id) = v["id"].as_str() { ids.insert(id, &v["command"]); }
    }
    for list in ["actions","keybindings"] {
        for (i,v) in array(p, list, &root[list]).iter().enumerate() {
            let path = format!("{list}[{i}]");
            unknown(p,&path,v,&["keys","command","id"]);
            let cmd = v.get("command").or_else(|| ids.get(v["id"].as_str()?).copied());
            if let Some(obj) = cmd.filter(|c| c.is_object()) { unknown(p,&format!("{path}.command"),obj,&["action","split","delta"]); }
            let command = cmd.and_then(action);
            if v.get("keys").is_none() && v.get("id").is_some() && command.is_some() { continue; }
            let keys = &v["keys"];
            if let Some(key) = keys.as_str() { bind(p,&path,command,key); }
            else if let Some(keys) = keys.as_array() { for key in keys { bind(p,&path,command.clone(),key.as_str().unwrap_or("")); } }
            else { p.skipped.push(path); }
        }
    }
    Ok(())
}

fn parse_toml(p: &mut Preview, name: &str, root: &Value) {
    unknown(p,"",root,&["font","colors","window","terminal","keyboard","product","source"]);
    font(p,&root["font"],"font","",false);
    let colors = &root["colors"];
    if colors.is_object() {
        let mut scheme = default_scheme(name);
        unknown(p,"colors",colors,&["primary","normal","bright"]);
        unknown(p,"colors.primary",&colors["primary"],&["foreground","background"]);
        primary(p,"colors.primary",&colors["primary"],&mut scheme);
        for (offset, section) in [(0,"normal"),(8,"bright")] {
            let path = format!("colors.{section}");
            unknown(p,&path,&colors[section],&ANSI);
            for (i,key) in ANSI.iter().enumerate() { if let Some(c) = read_color(p,&path,&colors[section],key) { scheme.colors[offset+i] = c; } }
        }
        p.add(Change::Scheme(scheme), "");
    }
    let window = &root["window"];
    unknown(p,"window",window,&["opacity","padding"]);
    if let Some(opacity) = window.get("opacity") {
        if let Some(n) = opacity.as_f64().filter(|v| (0.2..=1.0).contains(v)) { p.add(Change::Opacity(n as f32),""); }
        else { p.skipped.push("window.opacity".into()); }
    }
    if let Some(pad) = window.get("padding") {
        unknown(p,"window.padding",pad,&["x","y"]);
        let axis = |key| pad.get(key).map_or(Some(0.0), Value::as_f64).filter(|v| (0.0..=100.0).contains(v));
        match (axis("x"),axis("y")) {
            (Some(x),Some(y)) if pad.is_object() => p.add(Change::Padding(x as f32,y as f32),""),
            _ => p.skipped.push("window.padding".into()),
        }
    }
    unknown(p,"terminal",&root["terminal"],&["shell"]);
    let shell = &root["terminal"]["shell"];
    if !shell.is_null() {
        unknown(p,"terminal.shell",shell,&["program","args"]);
        let args = shell.get("args").map_or(Some(Vec::new()), |a| a.as_array()?.iter().map(|v| v.as_str().map(str::to_owned)).collect());
        if let (Some(command), Some(args)) = (string(shell,"program"), args) {
            let name = command.rsplit(['/', '\\']).next().unwrap_or(&command).to_owned();
            let scheme = colors.is_object().then(|| p.entries.iter().find_map(|e| if let Change::Scheme(s) = &e.change { Some(s.name.clone()) } else { None })).flatten();
            p.add(Change::Profile(Box::new(Profile { name, command, args, scheme, ..Default::default() })),"");
        } else { p.skipped.push("terminal.shell".into()); }
    }
    unknown(p,"keyboard",&root["keyboard"],&["bindings"]);
    for (i,v) in array(p, "keyboard.bindings", &root["keyboard"]["bindings"]).iter().enumerate() {
        let path = format!("keyboard.bindings[{i}]");
        unknown(p,&path,v,&["key","mods","action"]);
        if v.get("mode").is_some() || v.get("chars").is_some() { p.skipped.push(path); continue; }
        let key = v["key"].as_str().unwrap_or_default();
        let key = match key { "Equals" => "=", "Minus" => "-", "Comma" => ",", "Period" => ".", s => s.strip_prefix("Key").unwrap_or(s) };
        let mods = v["mods"].as_str().unwrap_or("").split('|').map(str::trim).filter(|s| !s.is_empty()).map(|s| match s { "Control" => "Ctrl", "Command" => "Meta", s => s }).collect::<Vec<_>>().join("+");
        let binding = if mods.is_empty() { key.into() } else { format!("{mods}+{key}") };
        bind(p,&path,action(&v["action"]),&binding);
    }
}

#[cfg(test)]
#[path = "../test/terminal_import.rs"]
mod tests;
