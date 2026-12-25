use crate::config::{Config, CursorStyle};
use crate::overlay::OverlayKind;
use crate::profile::Profile;
use aster_vt::{CursorShape, Options};
use std::time::Duration;
use super::{Effect, App};

pub(super) fn effective_background_blur(appearance: &crate::config::Appearance) -> f32 {
    if appearance.opacity < 1.0 && appearance.background_blur > 0.0 {
        appearance.background_blur.min(1.0)
    } else {
        0.0
    }
}

impl App {
    pub fn set_system_language(&mut self, code: &str) {
        self.system_language = code.to_owned();
        self.apply_language();
    }

    pub fn system_language(&self) -> &str {
        &self.system_language
    }

    pub(super) fn apply_language(&mut self) {
        let code = crate::i18n::resolve(&self.config.appearance.language, &self.system_language);
        crate::i18n::set_language(code);
        self.dirty = true;
    }

    pub fn set_detected_profiles(&mut self, profiles: Vec<Profile>) {
        if self.detected != profiles {
            self.detected = profiles;
            self.refresh_extension_contributions();
            self.dirty = true;
        }
    }

    fn rebuild_keymap(&mut self) {
        self.keymap = self.extension_keymap();
        for page in self.settings.iter_mut().chain(self.settings_stash.iter_mut()) {
            page.shortcut_keys = self.keymap.texts();
            page.invalidate_measurements();
        }
    }

    pub(crate) fn refresh_extension_contributions(&mut self) {
        self.profile_badges.get_mut().clear();
        self.profiles.clone_from(&self.detected);
        self.profiles.extend(self.config.profiles.iter().cloned());
        self.profiles.extend(self.extension_profiles());
        self.reset_shortcut();
        self.rebuild_keymap();
        self.sync_profile_page();
        self.sync_profile_sidebar();
        self.refresh_profile_choices();
        self.refresh_extension_schemes();
        self.restyle();
    }

    pub fn set_system_animations(&mut self, on: bool) {
        let before = self.animations();
        self.system_animations = on;
        let after = self.animations();
        if after == before {
            return;
        }
        if after {
            self.reset_blink();
        } else {
            self.reset_animations();
        }
        self.apply_terminal_options();
    }

    pub fn set_config(&mut self, mut config: Config) {
        if self.config.appearance.ui_font != config.appearance.ui_font {
            if let Some(notice) = &mut self.update_notice { notice.wrap_key = None; }
        }
        let had_preview = self.scheme_preview.take().is_some();
        if self.overlay.as_ref().is_some_and(|o| o.kind == OverlayKind::Schemes) { self.overlay = None; }
        config.normalize_geometry();
        let archive_changed = self.config.terminal.archive_history_mb != config.terminal.archive_history_mb;
        let options_changed = crate::config_changes::terminal_options(&self.config, &config);
        let style_changed = had_preview || crate::config_changes::style(&self.config, &config);
        if !config.mouse.hide_while_typing { self.hide_pointer(false); }
        let background_changed = self.config.appearance.background_image != config.appearance.background_image;
        let schemes_changed = self.config.color_schemes != config.color_schemes;
        let selection_changed = self.config.appearance.color_scheme != config.appearance.color_scheme
            || self.config.appearance.light_color_scheme != config.appearance.light_color_scheme;
        let highlights_changed = self.config.highlights != config.highlights;
        let changed_version = config.version != self.config.version;
        let extensions_changed = self.config.extensions.disabled != config.extensions.disabled;
        let extension_index_changed = self.config.extensions.index_url != config.extensions.index_url;
        let profiles_changed = extensions_changed || self.config.groups != config.groups || self.config.profiles != config.profiles || self.config.hidden_profiles != config.hidden_profiles || self.config.profile_defaults != config.profile_defaults || self.config.terminal.profile != config.terminal.profile;
        let visibility_changed = self.config.builtin_profiles != config.builtin_profiles;
        let keymap_changed = extensions_changed || self.config.hotkeys != config.hotkeys || self.config.appearance.mru_tabs != config.appearance.mru_tabs;
        let sidebar_changed = profiles_changed || visibility_changed || self.config.appearance.profile_sidebar != config.appearance.profile_sidebar;
        let blink_changed = self.config.appearance.animations != config.appearance.animations
            || self.config.terminal.cursor_blink != config.terminal.cursor_blink
            || self.config.terminal.cursor_blink_style != config.terminal.cursor_blink_style;
        let activity_changed = self.config.notifications.activity != config.notifications.activity
            || self.config.notifications.activity_silence_seconds != config.notifications.activity_silence_seconds;
        self.mru.cancel();
        let blur = effective_background_blur(&config.appearance);
        if config.appearance.backdrop != self.config.appearance.backdrop || blur != effective_background_blur(&self.config.appearance) {
            self.effects.push(Effect::Surface { backdrop: config.appearance.backdrop, blur });
        }
        let sync_changed = !self.config.sync.same_store(&config.sync) || self.config.sync.ready() != config.sync.ready();
        if profiles_changed || config.quick_select != self.config.quick_select {
            self.invalid_quick_pattern = config.invalid_quick_select_patterns().next().cloned();
        }
        let font_plan = config.font_plan();
        if *self.font_plan != font_plan { self.font_plan = std::sync::Arc::new(font_plan); }
        let tables_changed = !self.config.key_tables.keys().eq(config.key_tables.keys());
        if self.config.key_tables != config.key_tables { self.key_table = None; }
        if self.config.terminal.command_history != config.terminal.command_history {
            for p in self.panes.values() { p.terminal.lock().record_completed_commands(config.terminal.command_history && !p.profile.private && !p.profile.viewer); }
        }
        if self.config.appearance.window_frame != config.appearance.window_frame {
            self.frame_override = None;
            self.effects.push(Effect::WindowFrame(config.appearance.window_frame));
        }
        if self.config.privacy != config.privacy {
            if self.overlay.as_ref().is_some_and(|o| o.kind.searches_output()) { self.close_overlay(); }
            self.secret_patterns = config.privacy.patterns();
            if self.secret_patterns.is_some() && (self.config.privacy.mask_secrets == crate::config::MaskSecrets::Off
                || self.config.privacy.secret_patterns != config.privacy.secret_patterns) {
                self.discard_closed_output();
            }
            self.effects.push(Effect::LogMask(self.secret_patterns.clone()));
            if config.privacy.mask_secrets != crate::config::MaskSecrets::Off { self.last_mask_mode = config.privacy.mask_secrets; }
            for pane in self.panes.values_mut() {
                pane.screen_mask = Default::default();
                pane.decoration_text = Default::default();
            }
        }
        let tab_rules_changed = self.config.tab_rules != config.tab_rules || self.config.terminal.header_user_vars != config.terminal.header_user_vars;
        self.settings_display.clear();
        if self.overlay.as_ref().is_some_and(|o| matches!(o.kind, OverlayKind::EnvSets(_))) && self.config.env_sets != config.env_sets {
            self.overlay = None;
            self.output_notice(crate::i18n::t("Environment sets changed. Select again."));
        }
        if self.config.macros != config.macros { self.macro_revision = self.macro_revision.wrapping_add(1); }
        if self.config.snapshots != config.snapshots { self.snapshot_revision = self.snapshot_revision.wrapping_add(1); }
        let snippets_changed = self.snippet_panel.is_some() && self.config.snippets != config.snippets;
        let client_changed = self.system_ssh.is_none() && self.config.ssh.client != config.ssh.client;
        self.config = config;
        if client_changed { self.refresh_quick_ssh(); }
        if tab_rules_changed {
            self.tab_matchers = crate::tab_rules::compile(&self.config.tab_rules);
            self.refresh_tab_rules(true);
        }
        if highlights_changed || profiles_changed {
            self.compile_highlights();
        }
        if extension_index_changed { self.extension_index_changed(); }
        if profiles_changed {
            self.profile_badges.get_mut().clear();
            self.profiles.clone_from(&self.detected);
            self.profiles.extend(self.config.profiles.iter().cloned());
            self.profiles.extend(self.extension_profiles());
        }
        self.reset_shortcut();
        if keymap_changed {
            self.rebuild_keymap();
        }
        if sync_changed { self.sync_settings_changed(); }
        if background_changed { self.request_background_image(); }
        self.update_restart_pending();
        if profiles_changed || visibility_changed {
            self.sync_profile_page();
            self.refresh_profile_choices();
        } else if tables_changed {
            self.sync_dynamic_shortcuts();
            self.refresh_dynamic_commands();
        }
        if sidebar_changed { self.sync_profile_sidebar(); }
        if snippets_changed { self.refresh_snippets(true); }
        self.update_announcer(self.clock());
        if activity_changed { self.reset_activity_tracking(); }
        if schemes_changed || extensions_changed { self.refresh_extension_schemes(); }
        else if selection_changed {
            for page in self.settings.iter_mut().chain(self.settings_stash.iter_mut()).filter(|p| p.colors_page()) {
                page.resolve_scheme(&self.config.appearance);
                if !page.query.is_empty() { page.refilter(); }
                page.select_effective_scheme();
            }
        }
        if !self.animations() {
            self.reset_animations();
        } else if blink_changed {
            self.reset_blink();
        }
        self.apply_language();
        if changed_version { self.warn_read_only_config(); }
        if options_changed { self.apply_terminal_options(); }
        if archive_changed && self.search.is_some() { self.rerun_search(); }
        if style_changed || schemes_changed || extensions_changed || profiles_changed || tab_rules_changed { self.restyle(); }
        self.dirty = true;
    }

    fn apply_terminal_options(&self) {
        let options = self.options();
        for (&pane_id,p) in &self.panes {
            let mut vt = p.terminal.lock();
            vt.multiplexer_integration = self.config.terminal.multiplexer_integration && !self.multiplexers.routes.contains_key(&pane_id);
            vt.force_graphemes(self.config.terminal.grapheme_clusters == crate::config::GraphemeClusters::Always);
            vt.set_detect_progress(self.config.terminal.detect_progress);
            vt.configure_images(self.config.terminal.images,self.config.terminal.images_memory_mb);
            vt.image_file_transfer = self.config.terminal.image_file_transfer;
            vt.archive_limit(self.config.terminal.archive_history_mb);
            if *vt.options() != options { vt.set_options(options.clone()); }
        }
    }

    pub(crate) fn options(&self) -> Options {
        let cursor = match self.config.terminal.cursor {
            CursorStyle::Block => CursorShape::Block,
            CursorStyle::Beam => CursorShape::Beam,
            CursorStyle::Underline => CursorShape::Underline,
        };
        Options { scrollback: self.config.terminal.scrollback_lines, cursor, blink: self.cursor_blink_enabled(), word_separators: self.config.terminal.word_separator.clone() }
    }

    pub(crate) fn push_save_config(&mut self) {
        self.settings_display.clear();
        if self.config.read_only() {
            return self.warn_read_only_config();
        }
        let text = self.config.to_text();
        self.effects.push(Effect::SaveConfig(text));
    }

    pub fn warn_read_only_config(&mut self) {
        if self.config.read_only() {
            self.toast(self.config.read_only_message(), Duration::from_secs(8));
        }
    }
}
