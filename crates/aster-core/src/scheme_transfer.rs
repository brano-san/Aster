use crate::app::{App, Effect, TOAST};
use crate::config::CustomScheme;
use crate::i18n::{t, tf, tn};
use crate::notices::Toast;
use aster_vt::{Palette, Rgb};
use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize, Serialize)]
struct SchemeFile {
    #[serde(rename = "color-schemes", default)]
    schemes: Vec<CustomScheme>,
}

fn hex(c: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

fn from_palette(name: &str, palette: &Palette) -> CustomScheme {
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

pub(crate) fn parse_scheme_file(file: &str, text: &str) -> Result<Vec<CustomScheme>, String> {
    if let Ok(parsed) = toml::from_str::<SchemeFile>(text) {
        if !parsed.schemes.is_empty() {
            if let Some(bad) = parsed.schemes.iter().find(|scheme| scheme.palette().is_none() || scheme.name.trim().is_empty()) {
                return Err(tf("The scheme \u{201c}{name}\u{201d} has invalid colors", &[("name", &bad.name)]));
            }
            return Ok(parsed.schemes);
        }
    }
    if let Some(palette) = aster_vt::schemes::parse_xresources(text) {
        let name = stem(file).trim();
        return Ok(vec![from_palette(if name.is_empty() { "Imported" } else { name }, &palette)]);
    }
    Err(t("Not a recognized color scheme file").to_owned())
}

pub(crate) fn unique_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_owned();
    }
    (2..).map(|n| format!("{name} {n}")).find(|candidate| !taken(candidate)).unwrap_or_else(|| name.to_owned())
}

pub(crate) fn export_text(schemes: &[CustomScheme]) -> String {
    toml::to_string_pretty(&SchemeFile { schemes: schemes.to_vec() }).unwrap_or_default()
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
        let mut config = self.config.clone();
        let mut imported = Vec::new();
        let mut skipped = Vec::new();
        for (file, text) in files {
            match text.and_then(|text| parse_scheme_file(&file, &text)) {
                Ok(schemes) => {
                    for mut scheme in schemes {
                        let builtin = self.schemes.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
                        scheme.name = unique_name(scheme.name.trim(), |candidate| {
                            config.color_schemes.iter().any(|s| s.name.eq_ignore_ascii_case(candidate)) || builtin.iter().any(|s| s.eq_ignore_ascii_case(candidate))
                        });
                        imported.push(scheme.name.clone());
                        config.color_schemes.push(scheme);
                    }
                }
                Err(error) => skipped.push(format!("{}: {error}", stem(&file))),
            }
        }
        if !imported.is_empty() {
            self.set_config(config);
            self.push_save_config();
            if let Some(page) = self.settings.as_mut() {
                page.refilter();
            }
        }
        let mut message = tn("Imported {n} color scheme|Imported {n} color schemes", imported.len() as u64);
        if !skipped.is_empty() {
            message = tf("{imported}; skipped: {skipped}", &[("imported", &message), ("skipped", &skipped.join("; "))]);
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
