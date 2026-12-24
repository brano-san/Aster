use crate::config::SchemeMode;
use crate::overlay::OverlayKind;
use crate::panes::PaneId;
use crate::theme::Theme;
use aster_vt::schemes::Scheme;
use aster_vt::Palette;
use super::App;

impl App {
    pub fn set_surface(&mut self, translucent: bool, backdrop: bool) {
        if (self.translucent, self.backdrop) != (translucent, backdrop) {
            self.translucent = translucent;
            self.backdrop = backdrop;
            self.restyle();
        }
    }

    pub fn is_dark(&self) -> bool {
        self.theme.dark
    }

    pub(super) fn restyle(&mut self) {
        let dark = self.scheme_is_dark();
        let fallback = if dark { Palette::DARK } else { Palette::LIGHT };
        self.profile_palettes.get_mut().clear();
        let mut palette = self.extended_palette(self.scheme(self.current_scheme()).unwrap_or(fallback));
        palette.bold_is_bright = self.config.terminal.draw_bold_text_in_bright_colors;
        self.palette = palette;
        for (&id, pane) in &self.panes { pane.terminal.lock().set_palette(self.pane_palette(id)); }
        let mut theme = if self.config.appearance.ui_from_scheme { Theme::from_palette(&palette) } else { Theme::fixed(&palette, dark) };
        let opacity = if self.translucent { self.config.appearance.opacity.clamp(0.2, 1.0) } else { 1.0 };
        let alpha = (opacity * 255.0).round() as u8;
        theme.background = theme.background.alpha(alpha);
        theme.chrome = theme.chrome.alpha(if self.backdrop { 0 } else { alpha });
        self.theme = theme;
        self.dirty = true;
    }

    fn custom_schemes(&self) -> Vec<Scheme> {
        self.config
            .color_schemes
            .iter()
            .filter_map(|c| {
                let palette = c.palette()?;
                Some(Scheme { name: c.name.clone(), palette })
            })
            .collect()
    }

    pub(crate) fn available_schemes(&self) -> impl Iterator<Item = (Scheme, bool, Option<&str>)> + '_ {
        self.custom_schemes().into_iter().map(|s| (s, true, None))
            .chain(self.schemes.iter().cloned().map(|s| (s, false, None)))
            .chain(self.extension_color_schemes.iter().map(|(s, source)| (s.clone(), false, Some(source.as_str()))))
    }

    pub fn scheme_names(&self) -> Vec<String> {
        self.config.color_schemes.iter().filter(|s| s.palette().is_some()).map(|s| s.name.clone())
            .chain(self.schemes.iter().map(|s| s.name.clone()))
            .chain(self.extension_color_schemes.iter().map(|(s, _)| s.name.clone())).collect()
    }

    pub(crate) fn scheme(&self, name: &str) -> Option<Palette> {
        self.config.color_schemes.iter().filter(|s| s.name.eq_ignore_ascii_case(name)).find_map(|s| s.palette())
            .or_else(|| self.schemes.iter().find(|s| s.name.eq_ignore_ascii_case(name)).map(|s| s.palette))
            .or_else(|| self.extension_color_schemes.iter().find(|(s, _)| s.name.eq_ignore_ascii_case(name)).map(|(s, _)| s.palette))
    }

    pub(super) fn refresh_extension_schemes(&mut self) {
        self.extension_color_schemes = self.extension_schemes(self.config.color_schemes.iter().map(|s| s.name.clone())
            .chain(self.schemes.iter().map(|s| s.name.clone())));
        self.sync_scheme_rows();
    }

    pub(crate) fn extended_palette(&self, palette: Palette) -> Palette {
        let palette = palette.with_faint_opacity(self.config.font.faint_opacity);
        if self.config.colors.generate_256 { palette.with_extended_colors(self.config.colors.harmonious) } else { palette }
    }

    fn tab_style_value<'a>(&self, profile: Option<&'a str>, rule: Option<&'a str>) -> Option<&'a str> {
        let profile = profile.filter(|s| !s.is_empty());
        if self.config.tab_rules_override_profile { rule.or(profile) } else { profile.or(rule) }
    }

    pub(crate) fn pane_palette(&self, id: PaneId) -> Palette {
        let Some(pane) = self.panes.get(&id) else { return self.palette };
        let rule = pane.tab_rule.index.and_then(|i| self.config.tab_rules.get(i)).and_then(|r| r.scheme.as_deref());
        let Some(name) = self.tab_style_value(pane.profile.scheme.as_deref(), rule) else { return self.palette };
        let cached = self.profile_palettes.borrow().get(name).copied();
        let mut palette = match cached {
            Some(palette) => palette,
            None => {
                let Some(palette) = self.scheme(name) else { return self.palette };
                let palette = self.extended_palette(palette);
                self.profile_palettes.borrow_mut().insert(name.to_owned(), palette);
                palette
            }
        };
        palette.bold_is_bright = self.palette.bold_is_bright;
        palette
    }

    fn scheme_is_dark(&self) -> bool {
        match self.config.appearance.color_scheme_mode {
            SchemeMode::Dark => true,
            SchemeMode::Light => false,
            SchemeMode::Auto => self.system_dark,
        }
    }

    pub(crate) fn active_scheme_tab(&self) -> crate::settings_colors::SchemeTab {
        if self.scheme_is_dark() {
            crate::settings_colors::SchemeTab::Dark
        } else {
            crate::settings_colors::SchemeTab::Light
        }
    }

    pub(crate) fn current_scheme(&self) -> &str {
        let tab = self.active_scheme_tab();
        if let Some((target, name)) = &self.scheme_preview {
            if *target == tab && self.overlay.as_ref().is_some_and(|o| o.kind == OverlayKind::Schemes) { return name; }
        }
        tab.name(&self.config.appearance)
    }

    pub(crate) fn cancel_scheme_preview(&mut self) {
        if self.scheme_preview.take().is_some() { self.restyle(); }
    }

    pub(crate) fn clear_stale_preview(&mut self) {
        if self.scheme_preview.is_some() && self.overlay.as_ref().is_none_or(|o| o.kind != OverlayKind::Schemes) {
            self.cancel_scheme_preview();
        }
    }

    pub(super) fn apply_scheme(&mut self, name: String) {
        if self.scheme(&name).is_none() { return self.cancel_scheme_preview(); }
        if self.config.read_only() { return self.warn_read_only_config(); }
        let tab = self.scheme_preview.as_ref().map_or_else(|| self.active_scheme_tab(), |(tab, _)| *tab);
        let mut config = self.config.clone();
        *tab.name_mut(&mut config.appearance) = name;
        self.set_config(config);
        self.push_save_config();
    }

    pub(crate) fn tab_color(&self, index: usize) -> Option<aster_gfx::render::Color> {
        let tab = self.tabs.get(index)?;
        let hex = tab.color.as_deref().or_else(|| {
            let pane = self.panes.get(&tab.focus)?;
            let rule = pane.tab_rule.index.and_then(|i| self.config.tab_rules.get(i)).and_then(|r| r.color.as_deref());
            self.tab_style_value(pane.profile.color.as_deref(), rule)
        })?;
        aster_vt::schemes::parse_hex(hex).map(crate::theme::color)
    }

    pub(crate) fn preview_scheme(&mut self) {
        if self.config.read_only() { return; }
        let Some(o) = self.overlay.as_ref().filter(|o| o.kind == OverlayKind::Schemes) else { return };
        if let Some(v) = o.selected_value() {
            if !v.eq_ignore_ascii_case(self.current_scheme()) {
                let tab = self.scheme_preview.as_ref().map_or_else(|| self.active_scheme_tab(), |(tab, _)| *tab);
                self.scheme_preview = Some((tab, v));
                self.restyle();
            }
        }
    }
}
