use crate::app::{App, Effect};
use crate::config::CustomScheme;
use crate::i18n::{t, tf};
use crate::keymap::{format_binding, parse_binding, Action, Keymap};
use crate::overlay::{Overlay, OverlayKind, Pick};
use crate::profile::Profile;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

pub fn file_error() -> String { t("Choose a configuration file smaller than 4 MB").into() }
pub fn format_error() -> String { t("Unrecognized terminal configuration format").into() }

pub fn default_scheme(name: &str) -> CustomScheme {
    crate::scheme_transfer::from_palette(name, &aster_vt::Palette::DARK)
}

pub fn normalize_scheme_names(preview: &mut Preview, source: &str) {
    for entry in &mut preview.entries {
        let name = match &mut entry.change {
            Change::Scheme(scheme) => &mut scheme.name,
            Change::Profile(profile) => if let Some(name) = &mut profile.scheme { name } else { continue },
            _ => continue,
        };
        *name = crate::scheme_transfer::imported_name(name, source).to_owned();
    }
}

#[derive(Clone, Debug)]
pub enum Change {
    Profile(Box<Profile>),
    Scheme(CustomScheme),
    Font(String),
    Size(f32),
    Opacity(f32),
    Padding(f32, f32),
    Binding(Action, String),
}

impl Change {
    fn takes_input(&self) -> bool {
        let Self::Binding(_, text) = self else { return false };
        let Some(chord) = crate::keymap::Chord::parse(text) else { return false };
        let mods = chord.mods;
        !mods.any() || mods.ctrl && !mods.shift && !mods.alt && !mods.meta
            && matches!(chord.key, crate::input::Key::Char(c) if c.is_alphabetic() || c == '[')
    }

    fn label(&self) -> String {
        match self {
            Self::Profile(profile) => profile.name.clone(),
            Self::Scheme(scheme) => scheme.name.clone(),
            Self::Font(_) => t("Global font family").into(),
            Self::Size(_) => t("Global font size").into(),
            Self::Opacity(_) => t("Window opacity").into(),
            Self::Padding(..) => t("Window padding").into(),
            Self::Binding(action, _) => action.label(),
        }
    }

    fn detail(&self) -> String {
        match self {
            Self::Profile(profile) => profile.command.clone(),
            Self::Scheme(_) => t("Color scheme").into(),
            Self::Binding(_, key) if self.takes_input() => format!("{key} · {}", t("Would take the key from programs")),
            Self::Font(name) | Self::Binding(_, name) => name.clone(),
            Self::Opacity(n) => format!("{:.0}%", n * 100.0),
            Self::Size(n) => n.to_string(),
            Self::Padding(x, y) => format!("{x} × {y}"),
        }
    }

    fn independent(&self) -> bool {
        matches!(self, Self::Profile(_) | Self::Scheme(_))
    }

    fn alternative(&self, other: &Self) -> bool {
        matches!((self, other), (Self::Font(_), Self::Font(_)) | (Self::Size(_), Self::Size(_))
            | (Self::Opacity(_), Self::Opacity(_)) | (Self::Padding(..), Self::Padding(..)))
            || matches!((self, other), (Self::Binding(_, a), Self::Binding(_, b)) if a == b)
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub change: Change,
    source: String,
    pub(crate) checked: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Preview {
    pub entries: Vec<Entry>,
    pub skipped: Vec<String>,
}

impl Preview {
    pub fn add(&mut self, change: Change, source: &str) {
        let checked = change.independent() || !change.takes_input() && !self.entries.iter().any(|e| e.checked && change.alternative(&e.change));
        self.entries.push(Entry { change, checked, source: source.into() });
    }

    fn picks(&self) -> Vec<Pick> {
        let mut picks = vec![Pick { label: t("Apply selected settings").into(), value: "apply".into(), disabled: !self.entries.iter().any(|e| e.checked), ..Default::default() }];
        picks.extend(self.entries.iter().enumerate().map(|(i, e)| {
            let detail = e.change.detail();
            Pick { label: e.change.label(), hint: if e.source.is_empty() { detail } else { format!("{} · {detail}", e.source) }, value: i.to_string(), ..Default::default() }
        }));
        picks.extend(self.skipped.iter().map(|path| Pick { label: path.clone(), hint: t("Skipped").into(), disabled: true, ..Default::default() }));
        picks
    }

    fn toggle(&mut self, index: usize) {
        let Some(entry) = self.entries.get(index) else { return };
        let on = !entry.checked;
        if on && !entry.change.independent() {
            let change = entry.change.clone();
            for entry in &mut self.entries { if change.alternative(&entry.change) { entry.checked = false; } }
        }
        self.entries[index].checked = on;
    }
}

#[derive(Clone, Debug)]
pub enum Request { Discover, Browse(Option<PathBuf>), Open(PathBuf) }

pub enum Reply { Sources(Vec<PathBuf>), Directory(PathBuf, Vec<(String, bool)>), Preview(Preview) }

impl App {
    pub(crate) fn request_terminal_import(&mut self, request: Request) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.overlay = Some(Overlay::new(OverlayKind::TerminalImport(id), Vec::new()).opened(self.clock()));
        self.push(Effect::TerminalImport { id, request });
        self.dirty = true;
    }

    pub fn terminal_import_ready(&mut self, id: u64, reply: Result<Reply, String>) {
        let kind = OverlayKind::TerminalImport(id);
        let Some(overlay) = self.overlay.as_ref().filter(|o| o.kind == kind) else { return };
        let opened = overlay.opened_at;
        let mut preview = None;
        let picks = match reply {
            Ok(Reply::Sources(paths)) => {
                let mut picks: Vec<_> = paths.into_iter().map(|p| Pick { label: p.display().to_string(), value: format!("open:{}", p.display()), ..Default::default() }).collect();
                picks.push(Pick { label: t("Choose file…").into(), value: "browse".into(), ..Default::default() });
                picks
            }
            Ok(Reply::Directory(dir, entries)) => {
                let mut picks = Vec::new();
                if let Some(parent) = dir.parent() {
                    picks.push(Pick { label: t("Parent folder").into(), value: format!("dir:{}", parent.display()), hint: parent.display().to_string(), ..Default::default() });
                }
                picks.extend(entries.into_iter().map(|(name, folder)| {
                    let path = dir.join(&name);
                    let (label, action) = if folder { (format!("{name}/"), "dir") } else { (name, "open") };
                    Pick { label, value: format!("{action}:{}", path.display()), ..Default::default() }
                }));
                picks
            }
            Ok(Reply::Preview(value)) => {
                let picks = value.picks();
                preview = Some(Arc::new(value));
                picks
            }
            Err(error) => {
                self.toast(tf("Could not import settings: {error}", &[("error", &error)]), crate::app::TOAST);
                vec![Pick { label: t("Choose file…").into(), value: "browse".into(), ..Default::default() }]
            }
        };
        let mut overlay = Overlay::new(kind, picks).opened(opened);
        overlay.terminal_import = preview;
        self.overlay = Some(overlay);
        self.dirty = true;
    }

    pub(crate) fn choose_terminal_import(&mut self, value: &str) {
        if value == "browse" { return self.request_terminal_import(Request::Browse(None)); }
        if let Some(path) = value.strip_prefix("dir:") { return self.request_terminal_import(Request::Browse(Some(path.into()))); }
        if let Some(path) = value.strip_prefix("open:") { return self.request_terminal_import(Request::Open(path.into())); }
        let Some(o) = self.overlay.as_mut() else { return };
        let Some(preview) = o.terminal_import.as_mut() else { return };
        if value == "apply" {
            if !preview.entries.iter().any(|e| e.checked) { return; }
            let preview = preview.clone();
            self.overlay = None;
            self.apply_terminal_import(&preview);
        } else if let Ok(index) = value.parse() {
            Arc::make_mut(preview).toggle(index);
            o.items[0].disabled = !preview.entries.iter().any(|e| e.checked);
        }
        self.dirty = true;
    }

    fn apply_terminal_import(&mut self, preview: &Preview) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        let mut config = self.config.clone();
        let mut schemes = BTreeMap::new();
        let selected = || preview.entries.iter().filter(|e| e.checked).map(|e| &e.change);
        for change in selected() {
            if let Change::Scheme(scheme) = change {
                let mut imported = scheme.clone();
                imported.name = crate::scheme_transfer::unique_name(&scheme.name, |s| self.scheme(s).is_some() || config.color_schemes.iter().any(|c| c.name.eq_ignore_ascii_case(s)));
                schemes.insert(scheme.name.to_lowercase(), imported.name.clone());
                config.color_schemes.push(imported);
            }
        }
        let mut original = std::collections::HashSet::new();
        let mut bases = std::collections::HashMap::new();
        let mut occupied = std::collections::HashSet::new();
        let mut suffix = std::collections::HashMap::new();
        if selected().any(|change| matches!(change, Change::Profile(_))) {
            original.extend(self.profiles.iter().map(|p| p.id.as_str()));
            occupied.extend(config.profiles.iter().chain(&self.profiles).map(|p| p.id.clone()));
        }
        for change in selected() {
            match change {
                Change::Scheme(_) => {}
                Change::Profile(p) => {
                    let mut p = (**p).clone();
                    let base = bases.entry(crate::settings::slug(&p.name)).or_insert_with_key(|slug| {
                        crate::settings::profile_base(slug, |id| {
                            #[cfg(test)]
                            BASE_PROBES.set(BASE_PROBES.get() + 1);
                            original.contains(id)
                        })
                    }).clone();
                    p.id = if occupied.insert(base.clone()) { base } else {
                        let next = suffix.entry(base.clone()).or_insert(2);
                        loop {
                            let candidate = format!("{base}-{next}");
                            *next += 1;
                            if occupied.insert(candidate.clone()) { break candidate; }
                        }
                    };
                    if let Some(name) = p.scheme.as_mut() {
                        if let Some(actual) = schemes.get(&name.to_lowercase()) { name.clone_from(actual); }
                    }
                    config.profiles.push(p);
                }
                Change::Font(s) => config.terminal.font.clone_from(s),
                Change::Size(n) => config.terminal.font_size = *n,
                Change::Opacity(n) => config.appearance.opacity = *n,
                Change::Padding(x, y) => {
                    (config.terminal.padding_left, config.terminal.padding_right) = (*x, *x);
                    (config.terminal.padding_top, config.terminal.padding_bottom) = (*y, *y);
                }
                Change::Binding(action, text) => {
                    let Some(chords) = parse_binding(text) else { continue };
                    let keymap = Keymap::with_mru(&config.hotkeys, config.appearance.mru_tabs);
                    for other in keymap.actions_for_binding(&chords).filter(|a| *a != action) {
                        config.hotkeys.insert(other.id(), keymap.bindings_of(other).filter(|b| **b != chords).map(format_binding).collect());
                    }
                    let mut keys: Vec<_> = keymap.bindings_of(action).map(format_binding).collect();
                    if !keys.contains(text) { keys.push(text.clone()); }
                    config.hotkeys.insert(action.id(), keys);
                }
            }
        }
        if config != self.config { self.set_config(config); self.push_save_config(); }
        self.toast(t("Selected settings imported").into(), crate::app::TOAST);
    }
}

#[cfg(test)]
thread_local! { pub(crate) static BASE_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
#[path = "../test/terminal_import.rs"]
mod tests;
