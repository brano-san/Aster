use crate::app::App;
use crate::config::{Appearance, Config};
use crate::input::{Key, Mods};
use crate::i18n::t;
use crate::settings::{SchemeRow, SettingsPage};
use aster_gfx::render::Rect;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SchemeTab {
    #[default]
    Dark,
    Light,
}

impl SchemeTab {
    pub(crate) const ALL: [Self; 2] = [Self::Dark, Self::Light];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Dark => crate::i18n::t("Dark"),
            Self::Light => crate::i18n::t("Light"),
        }
    }

    pub(crate) fn name(self, appearance: &Appearance) -> &str {
        match self {
            Self::Dark => &appearance.color_scheme,
            Self::Light => &appearance.light_color_scheme,
        }
    }

    pub(crate) fn name_mut(self, appearance: &mut Appearance) -> &mut String {
        match self {
            Self::Dark => &mut appearance.color_scheme,
            Self::Light => &mut appearance.light_color_scheme,
        }
    }

    pub(crate) fn matches_setting(key: &str) -> bool {
        matches!(key, "appearance.color-scheme" | "appearance.light-color-scheme")
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SchemeBar {
    pub tabs: [Rect; 2],
    pub current: Rect,
    pub delete: Rect,
    pub cancel: Rect,
}

impl SchemeBar {
    pub(crate) fn new(area: Rect, scale: f32) -> Self {
        let gap = (6.0 * scale).round();
        let h = (30.0 * scale).round();
        let tab_w = (115.0 * scale).round().min((area.w - gap) / 2.0);
        let tabs = [Rect::new(area.x, area.y, tab_w, h), Rect::new(area.x + tab_w + gap, area.y, tab_w, h)];
        let w = tab_w.min((area.w * 0.27).round());
        let y = area.y + h + gap;
        let delete = Rect::new(area.right() - w, y, w, h);
        let cancel = Rect::new(delete.x - w - gap, y, w, h);
        let current = Rect::new(area.x + gap, y, (cancel.x - area.x - 2.0 * gap).max(0.0), h);
        Self { tabs, current, delete, cancel }
    }
}

fn replace_profile_scheme(value: &mut Option<String>, old: &str, new: Option<&str>) {
    if value.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(old)) {
        *value = new.map(str::to_owned);
    }
}

pub(crate) fn removed_rules(config: &Config, name: &str) -> usize {
    config.tab_rules.iter().filter(|rule| rule.color.is_none() && rule.scheme.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(name))).count()
}

fn replace_config_scheme(config: &mut Config, old: &str, new: Option<&str>) {
    let defaults = Appearance::default();
    for tab in SchemeTab::ALL {
        if tab.name(&config.appearance).eq_ignore_ascii_case(old) {
            *tab.name_mut(&mut config.appearance) = new.unwrap_or_else(|| tab.name(&defaults)).to_owned();
        }
    }
    for profile in &mut config.profiles {
        replace_profile_scheme(&mut profile.scheme, old, new);
    }
    config.tab_rules.retain_mut(|rule| {
        if !rule.scheme.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(old)) { return true; }
        rule.scheme = new.map(str::to_owned);
        rule.scheme.is_some() || rule.color.is_some()
    });
    for defaults in config.profile_defaults.values_mut().chain(config.groups.iter_mut().flat_map(|group| group.defaults.values_mut())) {
        replace_profile_scheme(&mut defaults.scheme, old, new);
    }
}

impl crate::settings::SettingsPage {
    pub(crate) fn resolve_scheme(&mut self, appearance: &Appearance) {
        let name = self.scheme_tab.name(appearance);
        let fallback = match self.scheme_tab { SchemeTab::Dark => "Aster Dark", SchemeTab::Light => "Aster Light" };
        let row = self.schemes.iter().find(|row| row.name.eq_ignore_ascii_case(name));
        self.effective_scheme = row.map_or(fallback, |row| row.name.as_str()).to_owned();
    }

    pub(crate) fn select_effective_scheme(&mut self) {
        if let Some(at) = self.scheme_item(&self.effective_scheme).and_then(|item| self.shown.iter().position(|&i| i == item)) {
            self.selected = at;
        }
    }
}

impl SettingsPage {
    pub(crate) fn scheme_buttons(&self, bar: SchemeBar) -> [(bool, Rect, &'static str); 3] {
        let scheme = self.scheme_item(&self.effective_scheme).and_then(|item| self.scheme_at(item));
        let custom = scheme.is_some_and(|row| row.custom);
        let pending = self.deleting_scheme.is_some();
        [
            (scheme.is_some() && !pending, if custom { bar.cancel } else { bar.delete }, t("Edit")),
            (pending, bar.cancel, t("Cancel")),
            (custom || pending, bar.delete, t("Delete scheme")),
        ]
    }
}

impl App {
    pub(crate) fn scheme_rows(&self) -> Vec<SchemeRow> {
        let rgb = |c: aster_vt::Rgb| u32::from_be_bytes([0, c.r, c.g, c.b]);
        let mut rows: Vec<_> = self.available_schemes().map(|(scheme, custom, source)| SchemeRow {
            name: scheme.name,
            custom,
            source: source.map(str::to_owned),
            foreground: rgb(scheme.palette.foreground),
            background: rgb(scheme.palette.background),
            colors: scheme.palette.ansi.map(rgb),
        }).collect();
        rows.sort_by_cached_key(|r| (!r.custom, r.name.to_lowercase()));
        rows
    }

    pub(crate) fn sync_scheme_rows(&mut self) {
        if self.settings.is_none() && self.settings_stash.is_none() {
            return;
        }
        let rows = self.scheme_rows();
        for page in self.settings.iter_mut().chain(self.settings_stash.iter_mut()) {
            page.schemes.clone_from(&rows);
            page.resolve_scheme(&self.config.appearance);
            page.refilter();
            if page.colors_page() { page.select_effective_scheme(); }
        }
    }

    pub(crate) fn select_scheme_tab(&mut self, tab: SchemeTab) {
        let Some(page) = self.settings.as_mut() else { return };
        page.scheme_tab = tab;
        page.deleting_scheme = None;
        page.resolve_scheme(&self.config.appearance);
        if !page.query.is_empty() { page.refilter(); }
        page.select_effective_scheme();
        self.reveal_selected();
    }

    pub(crate) fn apply_settings_scheme(&mut self, name: String) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        let tab = self.settings.as_ref().filter(|p| p.colors_page()).map_or_else(|| self.active_scheme_tab(), |p| p.scheme_tab);
        if tab.name(&self.config.appearance) != name {
            let mut config = self.config.clone();
            *tab.name_mut(&mut config.appearance) = name;
            self.set_config(config);
            self.push_save_config();
        }
    }

    pub(crate) fn scheme_bar_click(&mut self, bar: SchemeBar, x: f32, y: f32) -> bool {
        let Some(page) = self.settings.as_ref() else { return false };
        if page.deleting_scheme.is_some() {
            if bar.delete.contains(x, y) {
                self.delete_settings_scheme();
            } else if bar.cancel.contains(x, y) {
                self.settings.as_mut().unwrap().deleting_scheme = None;
            }
            return true;
        }
        if let Some(k) = bar.tabs.iter().position(|r| r.contains(x, y)) {
            self.select_scheme_tab(SchemeTab::ALL[k]);
            return true;
        }
        if bar.delete.contains(x, y) {
            self.request_scheme_deletion();
            return true;
        }
        false
    }

    pub(crate) fn scheme_bar_key(&mut self, key: Key, mods: Mods) -> bool {
        let Some(page) = self.settings.as_mut().filter(|p| p.colors_page() && !p.editing()) else { return false };
        if page.deleting_scheme.is_some() {
            match key {
                Key::Enter if mods == Mods::NONE => self.delete_settings_scheme(),
                Key::Escape => page.deleting_scheme = None,
                _ => {}
            }
            return true;
        }
        match key {
            Key::Left if mods.alt => self.select_scheme_tab(SchemeTab::Dark),
            Key::Right if mods.alt => self.select_scheme_tab(SchemeTab::Light),
            Key::Delete if mods == Mods::NONE => self.request_scheme_deletion(),
            _ => return false,
        }
        true
    }

    fn request_scheme_deletion(&mut self) {
        let Some(page) = self.settings.as_mut() else { return };
        let name = page.scheme_tab.name(&self.config.appearance);
        page.deleting_scheme = page.scheme_item(name).and_then(|i| page.scheme_at(i)).filter(|r| r.custom).map(|r| r.name.clone());
    }

    fn delete_settings_scheme(&mut self) {
        let Some(name) = self.settings.as_mut().and_then(|p| p.deleting_scheme.take()) else { return };
        if self.config.read_only() { return self.warn_read_only_config(); }
        let mut config = self.config.clone();
        let count = config.color_schemes.len();
        config.color_schemes.retain(|scheme| !scheme.name.eq_ignore_ascii_case(&name));
        if count == config.color_schemes.len() {
            return;
        }
        self.save_scheme_change(config, name, None);
    }

    pub fn replace_pane_scheme(&mut self, old: &str, new: Option<&str>) {
        for pane in self.panes.values_mut() {
            replace_profile_scheme(&mut pane.profile.scheme, old, new);
            replace_profile_scheme(&mut pane.source_profile.scheme, old, new);
        }
    }

    pub(crate) fn save_scheme_change(&mut self, mut config: Config, old: String, new: Option<String>) {
        replace_config_scheme(&mut config, &old, new.as_deref());
        self.replace_pane_scheme(&old, new.as_deref());
        self.set_config(config);
        self.push(crate::app::Effect::SaveSchemeChange { text: self.config.to_text(), old, new });
    }
}
