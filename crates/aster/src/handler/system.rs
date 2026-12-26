use super::*;

pub(super) fn close_with_placement(primary: bool, fullscreen: bool, docked: bool, save: impl FnOnce(), close: impl FnOnce()) {
    if primary && !fullscreen && !docked { save(); }
    close();
}

impl<P: Platform> Handler<P> {
    pub(super) fn refresh_profiles(&mut self) {
        let next = self.sources.profiles();
        if next != self.profiles {
            self.profiles.clone_from(&next);
            for state in self.windows.values_mut() {
                state.app.set_detected_profiles(next.clone());
            }
            self.refresh_jump_list();
        }
    }

    pub(super) fn scan_extensions(&self, config: &Config) {
        if self.extension_startup != crate::crash::ExtensionStartup::Enabled {
            return;
        }
        let language = aster_core::i18n::resolve(&config.appearance.language, &P::ui_language());
        self.extensions.privacy(&config.privacy);
        self.extensions.scan(config.extensions.disabled.clone(), language.into());
    }

    pub(super) fn refresh_jump_list(&mut self) {
        if cfg!(windows) && !capturing() {
            let next = aster_core::jump_list::build(&self.config, &self.profiles, &self.recent, &self.recent_folders);
            if self.jump_list.as_ref() != Some(&next) {
                self.shell_integration.jump_list(next.clone());
                self.jump_list = Some(next);
            }
        }
    }

    pub(super) fn set_url_scheme(&self, enabled: bool) {
        if cfg!(target_os = "linux") {
            self.desktop.registration(move || {
                if !P::set_url_scheme(enabled) { tracing::warn!("could not update the Aster URL scheme"); }
            });
        } else {
            self.shell_integration.url_scheme(enabled);
        }
    }

    pub(super) fn update_launcher(&self, config: &Config, change: Option<(WindowId, bool)>) {
        if self.launcher_installed.is_none() || std::env::var_os("ASTER_CAPTURE").is_some() {
            return;
        }
        let profiles: Vec<_> = config.profiles.iter().map(|p| p.name.clone()).collect();
        let events = self.store_events.clone();
        self.desktop.launcher(change.is_none(), move || {
            let result = P::update_launcher(&profiles, change.map(|(_, install)| install));
            events.post(StoreEvent::Launcher(change.map(|(id, _)| id), result));
        });
    }

    pub(super) fn apply_explorer_menu(&self, enabled: bool) {
        if std::env::var_os("ASTER_CAPTURE").is_some() {
            return;
        }
        let label = aster_core::settings::explorer_label();
        if cfg!(windows) {
            self.shell_integration.explorer(label, aster_core::settings::explorer_paste_label(), enabled);
            return;
        }
        self.desktop.send(move || {
            if !P::set_explorer_menu(label, enabled) {
                tracing::warn!("could not update the file manager menu");
            }
        });
    }

    pub(super) fn apply_autostart(&self, config: &Config) {
        if std::env::var_os("ASTER_CAPTURE").is_some() {
            return;
        }
        let enabled = config.system.autostart;
        let args: &[&str] = if crate::background_mode(config) { &["--hidden"] } else { &[] };
        self.desktop.send(move || {
            if let Err(e) = P::set_autostart(enabled, args) {
                tracing::warn!("autostart: {e}");
            }
        });
    }

    pub(super) fn dock_spec(&self) -> Option<DockSpec> {
        let a = &self.config.appearance;
        let edge = match a.dock {
            Dock::Off => return None,
            Dock::Top => Edge::Top,
            Dock::Bottom => Edge::Bottom,
            Dock::Left => Edge::Left,
            Dock::Right => Edge::Right,
        };
        Some(DockSpec { edge, fill: a.dock_fill, space: a.dock_space, on_top: a.dock_always_on_top, screen: self.config.dock.selection() })
    }

    pub(super) fn toggle_window(&mut self, window: &Win<P>) {
        let target = self.windows.get(&window.id()).and_then(|state| state.quake.target());
        let visible = window.is_visible();
        let show = !target.unwrap_or_else(|| visible && window.is_foreground());
        if show && visible && target.is_none() {
            if let Some(spec) = self.dock_spec() { window.dock(Some(spec)); }
        }
        self.quake_visibility(window, show);
    }

    pub(super) fn quake_visibility(&mut self, window: &Win<P>, visible: bool) {
        let spec = if self.windows.keys().min() == Some(&window.id()) { self.dock_spec() } else { None };
        if let Some(state) = self.windows.get_mut(&window.id()) {
            state.quake.set_visible(window, visible, spec, state.app.animations(), state.app.clock());
            if visible && state.surface.shown() { window.request_redraw(); }
        }
    }

    pub(super) fn apply_window_prefs(&mut self, window: &Win<P>) {
        if std::env::var_os("ASTER_CAPTURE").is_some() && std::env::var_os("ASTER_CAPTURE_PREFS").is_none() {
            return;
        }
        let spec = self.dock_spec();
        let (hotkey, dock) = self.applied.update(window.id(), &self.config.appearance.global_hotkey, spec);
        if hotkey {
            let name = self.config.appearance.global_hotkey.clone();
            let chord = Chord::parse(&name);
            if !name.trim().is_empty() && chord.is_none() {
                tracing::warn!("global hotkey {name:?} is not a valid key");
            }
            let (events, id) = (self.store_events.clone(), window.id());
            window.set_global_hotkey(chord.map(|c| (c.key, c.mods)), Box::new(move |bound| {
                if bound { return; }
                tracing::warn!("global hotkey {name} is unavailable");
                events.post(StoreEvent::HotkeyRefused(id, name));
            }));
        }
        if dock { window.dock(spec); }
    }

    fn remember_placement(&self, window: &Win<P>) {
        if self.config.window.remember_geometry && self.config_startup == ConfigStartup::Ready && !capturing() {
            *self.pending_placement.lock().unwrap() = Some(window.placement());
        }
    }

    pub(super) fn close_window(&self, window: &Win<P>) {
        close_with_placement(self.geometry_window == Some(window.id()), window.is_fullscreen(), self.dock_spec().is_some(),
            || self.remember_placement(window), || window.close());
    }
}
