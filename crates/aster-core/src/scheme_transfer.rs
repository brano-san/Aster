use crate::app::{App, Effect, TOAST};
use crate::config::CustomScheme;
use crate::i18n::{t, tf, tn};
use crate::notices::Toast;
use crate::overlay::{Overlay, OverlayKind, Pick};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) struct ImportEntry {
    scheme: CustomScheme,
    pub palette: Palette,
    pub checked: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ImportPreview {
    pub entries: Vec<ImportEntry>,
    groups: Vec<String>,
    errors: Vec<String>,
}
use aster_vt::Palette;
use crate::scheme_editor::hex;
use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize, Serialize)]
struct SchemeFile {
    #[serde(default, alias = "product", skip_serializing)]
    source: String,
    #[serde(rename = "color-schemes", default)]
    schemes: Vec<CustomScheme>,
}

pub fn from_palette(name: &str, palette: &Palette) -> CustomScheme {
    CustomScheme {
        name: name.to_owned(),
        foreground: hex(palette.foreground),
        background: hex(palette.background),
        cursor: Some(hex(palette.cursor)),
        cursor_text: palette.cursor_text.map(hex),
        selection: None,
        selection_text: None,
        colors: palette.ansi.iter().copied().map(hex).collect(),
    }
}

fn stem(file: &str) -> &str {
    let base = file.rsplit(['/', '\\']).next().unwrap_or(file);
    base.rsplit_once('.').map_or(base, |(stem, _)| stem)
}

pub(crate) fn imported_name<'a>(name: &'a str, source: &str) -> &'a str {
    let name = name.trim();
    let source = source.trim();
    if source.is_empty() { return name; }
    let mut chars = name.chars();
    for c in source.chars().filter(|c| !c.is_whitespace()) {
        if !chars.find(|ch| !ch.is_whitespace()).is_some_and(|ch| ch.eq_ignore_ascii_case(&c)) { return name; }
    }
    let rest = chars.as_str();
    let clean = rest.trim_start_matches([' ', '-', '–', '—']);
    if clean.is_empty() || rest == clean { name } else { clean }
}

#[cfg(test)]
fn parse_scheme_file(file: &str, text: &str) -> Result<Vec<CustomScheme>, String> {
    parse_entries(file, text).map(|entries| entries.into_iter().map(|entry| entry.scheme).collect())
}

fn parse_entries(file: &str, text: &str) -> Result<Vec<ImportEntry>, String> {
    if let Ok(parsed) = toml::from_str::<SchemeFile>(text) {
        if !parsed.schemes.is_empty() {
            let source = if parsed.source.is_empty() { stem(file) } else { &parsed.source };
            return parsed.schemes.into_iter().map(|mut scheme| {
                let Some(palette) = scheme.palette().filter(|_| !scheme.name.trim().is_empty()) else {
                    return Err(tf("The scheme \u{201c}{name}\u{201d} has invalid colors", &[("name", &scheme.name)]));
                };
                scheme.name = imported_name(&scheme.name, source).to_owned();
                Ok(ImportEntry { scheme, palette, checked: true })
            }).collect();
        }
    }
    if let Some(palette) = aster_vt::schemes::parse_xresources(text) {
        let source = text.lines().find_map(|line| {
            let (field, value) = line.trim().strip_prefix('!')?.split_once(':')?;
            field.trim().eq_ignore_ascii_case("source").then_some(value)
        }).unwrap_or_default();
        let name = imported_name(stem(file), source);
        let scheme = from_palette(if name.is_empty() { "Imported" } else { name }, &palette);
        return Ok(vec![ImportEntry { scheme, palette, checked: true }]);
    }
    Err(t("Not a recognized color scheme file").to_owned())
}

#[derive(Default)]
pub(crate) struct ImportNames {
    used: std::collections::HashSet<String>,
    next: std::collections::HashMap<String, usize>,
}

impl ImportNames {
    pub(crate) fn for_settings(app: &App) -> Self {
        let used = app.scheme_names().into_iter().chain(app.config.color_schemes.iter().map(|s| s.name.clone())).map(|s| s.to_ascii_lowercase()).collect();
        Self { used, ..Default::default() }
    }

    pub(crate) fn reserve(&mut self, name: &str) -> String {
        let key = name.to_ascii_lowercase();
        if self.used.insert(key.clone()) { return name.to_owned(); }
        let next = self.next.entry(key).or_insert(2);
        loop {
            let candidate = format!("{name} {next}");
            *next += 1;
            if self.used.insert(candidate.to_ascii_lowercase()) { return candidate; }
        }
    }
}

pub(crate) fn export_text(schemes: &[CustomScheme]) -> String {
    toml::to_string_pretty(&SchemeFile { schemes: schemes.to_vec(), ..Default::default() }).unwrap_or_default()
}

impl App {
    pub(crate) fn colors_page_open(&self) -> bool {
        self.settings.as_ref().is_some_and(|page| crate::settings::PAGES[page.page] == crate::settings::COLORS)
    }

    pub(crate) fn request_scheme_import(&mut self, paths: Vec<String>) {
        self.push(Effect::ReadSchemeFiles { paths });
    }

    pub fn import_scheme_files(&mut self, files: Vec<(String, Result<String, String>)>) {
        if files.is_empty() {
            return self.scheme_notice(t("Put color scheme files into the folder that opened, then run the command again").to_owned());
        }
        if self.config.read_only() {
            return self.warn_read_only_config();
        }
        let mut preview = ImportPreview::default();
        for (file, text) in files {
            match text.and_then(|text| parse_entries(&file, &text)) {
                Ok(schemes) => {
                    preview.groups.extend(std::iter::repeat_n(file, schemes.len()));
                    preview.entries.extend(schemes);
                }
                Err(error) => preview.errors.push(format!("{}: {error}", stem(&file))),
            }
        }
        if preview.entries.is_empty() {
            return self.finish_scheme_import(&preview);
        }
        self.scheme_imports.push_back(preview);
        self.offer_scheme_import();
    }

    pub(crate) fn offer_scheme_import(&mut self) {
        if self.scheme_imports.is_empty() || !self.claim_prompt() { return; }
        let Some(preview) = self.scheme_imports.pop_front() else { return };
        let mut picks = vec![Pick { label: t("Import").into(), value: "import".into(), ..Default::default() }];
        picks.extend(preview.entries.iter().zip(&preview.groups).enumerate().map(|(index, (entry, file))| {
            Pick { label: entry.scheme.name.clone(), group: file.clone(), value: index.to_string(), ..Default::default() }
        }));
        let mut overlay = Overlay::new(OverlayKind::ImportSchemes, picks).opened(self.clock());
        overlay.scheme_import = Some(Arc::new(preview));
        self.overlay = Some(overlay);
        self.guard_prompt(crate::pointer::Owner::Overlay);
        if !self.scheme_imports.is_empty() { self.claim_prompt(); }
        self.dirty = true;
    }

    pub(crate) fn choose_import(&mut self, value: &str) {
        let Some(preview) = self.overlay.as_mut().and_then(|o| o.scheme_import.as_mut()) else { return };
        if value == "import" {
            let preview = Arc::clone(preview);
            self.overlay = None;
            self.finish_scheme_import(&preview);
        } else if let Some(entry) = value.parse::<usize>().ok().and_then(|i| Arc::make_mut(preview).entries.get_mut(i)) {
            entry.checked = !entry.checked;
        }
        self.dirty = true;
    }

    fn finish_scheme_import(&mut self, preview: &ImportPreview) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        let mut config = self.config.clone();
        let mut imported = 0;
        let mut names = ImportNames::default();
        names.used.extend(config.color_schemes.iter().map(|s| s.name.to_ascii_lowercase()));
        names.used.extend(self.schemes.iter().map(|s| s.name.to_ascii_lowercase()));
        for entry in preview.entries.iter().filter(|e| e.checked) {
            let mut scheme = entry.scheme.clone();
            scheme.name = names.reserve(scheme.name.trim());
            config.color_schemes.push(scheme);
            imported += 1;
        }
        if imported > 0 {
            self.set_config(config);
            self.push_save_config();
            if let Some(page) = self.settings.as_mut() {
                page.refilter();
            }
        }
        let mut message = tn("Imported {n} color scheme|Imported {n} color schemes", imported);
        if !preview.errors.is_empty() {
            message = tf("{imported}; skipped: {skipped}", &[("imported", &message), ("skipped", &preview.errors.join("; "))]);
        }
        self.scheme_notice(message);
    }

    pub(crate) fn export_schemes(&mut self) {
        if self.config.color_schemes.is_empty() {
            return self.scheme_notice(t("There are no custom color schemes to export").to_owned());
        }
        let text = export_text(&self.config.color_schemes);
        self.push(Effect::OpenText { name: "color-schemes.toml".into(), text });
    }

    fn scheme_notice(&mut self, message: String) {
        self.tab_toast = Some(Toast::new(message, self.clock(), TOAST, false));
        self.dirty = true;
    }
}

#[cfg(test)]
#[path = "../test/scheme_transfer.rs"]
mod tests;
