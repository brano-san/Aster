use crate::profile::{Profile, ProfileDefaults, ProfileGroup};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub use aster_proto::ssh::WindowsAgent;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CursorStyle {
    #[default]
    Block,
    Beam,
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CursorBlinkStyle {
    #[default]
    Step,
    Smooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RightClick {
    Off,
    Menu,
    Paste,
    #[default]
    Clipboard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ClipboardWrite {
    #[default]
    Allow,
    Ask,
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ClipboardRead {
    Off,
    #[default]
    Ask,
    Allow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LinkModifier {
    #[default]
    None,
    Ctrl,
    Shift,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Bell {
    Off,
    #[default]
    Visual,
    Audible,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum GraphemeClusters {
    #[default]
    Auto,
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Identification {
    #[default]
    Aster,
    Xterm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SchemeMode {
    #[default]
    Dark,
    Light,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SshClient {
    #[default]
    Native,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Ssh {
    pub client: SshClient,
    pub share_connections: bool,
    pub remember_passwords: bool,
    pub forward_agent: bool,
    pub warn_on_close: bool,
    pub verify_host_keys: bool,
    pub windows_agent: WindowsAgent,
    pub agent_pipe: String,
    pub clear_after_connect: bool,
    pub x11_display: String,
}

impl Default for Ssh {
    fn default() -> Self {
        Self { client: SshClient::Native, share_connections: true, remember_passwords: true, forward_agent: false, warn_on_close: true,
            verify_host_keys: true, windows_agent: WindowsAgent::Auto, agent_pipe: String::new(), clear_after_connect: true, x11_display: String::new() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Backdrop {
    #[default]
    None,
    Acrylic,
    Mica,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Dock {
    #[default]
    Off,
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DockScreen {
    #[default]
    Current,
    Primary,
    Number(u32),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct DockSettings {
    #[serde(deserialize_with = "read_dock_screen")]
    pub screen: String,
}

fn read_dock_screen<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value {
        Number(u32),
        Text(String),
    }
    Ok(match Value::deserialize(deserializer)? {
        Value::Number(number) => number.to_string(),
        Value::Text(text) => text,
    })
}

impl Default for DockSettings {
    fn default() -> Self {
        Self { screen: "current".into() }
    }
}

impl DockSettings {
    pub fn selection(&self) -> DockScreen {
        let value = self.screen.trim();
        if value.eq_ignore_ascii_case("primary") {
            DockScreen::Primary
        } else if let Ok(number) = value.parse::<std::num::NonZeroU32>() {
            DockScreen::Number(number.get())
        } else {
            DockScreen::Current
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct SearchOptions {
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Terminal {
    pub header_user_vars: Vec<String>,
    pub font: String,
    pub font_stretch: String,
    pub font_bold: String,
    pub font_italic: String,
    pub font_bold_italic: String,
    pub font_ranges: Vec<crate::font_faces::FontRange>,
    pub font_weight: u16,
    pub font_weight_bold: u16,
    pub fallback_font: String,
    pub ligatures: bool,
    pub minimum_contrast_ratio: f32,
    pub font_size: f32,
    pub line_padding: f32,
    pub padding_top: f32,
    pub padding_bottom: f32,
    pub padding_right: f32,
    pub padding_left: f32,
    pub scrollback_lines: usize,
    pub archive_history_mb: usize,
    pub images: bool,
    pub image_file_transfer: aster_vt::ImageFileTransfer,
    pub multiplexer_integration: bool,
    pub images_memory_mb: usize,
    pub cursor: CursorStyle,
    pub cursor_blink: bool,
    pub cursor_blink_style: CursorBlinkStyle,
    pub alt_is_meta: bool,
    pub copy_on_select: bool,
    pub copy_as_html: bool,
    pub right_click: RightClick,
    pub link_modifier: LinkModifier,
    pub link_tooltip: bool,
    pub paste_on_middle_click: bool,
    pub bracketed_paste: bool,
    pub paste_raw_controls: bool,
    pub trim_whitespace_on_paste: bool,
    pub paste_newlines_as_spaces: bool,
    pub warn_on_multiline_paste: bool,
    pub large_paste_warning_kib: u32,
    pub clipboard_write: ClipboardWrite,
    pub clipboard_read: ClipboardRead,
    pub sudo_passwords: bool,
    pub bell: Bell,
    pub bell_attention: bool,
    pub draw_bold_text_in_bright_colors: bool,
    pub word_separator: String,
    pub open_files_in_viewer: bool,
    pub file_editor: String,
    pub scroll_on_input: bool,
    pub profile: String,
    #[serde(rename = "env")]
    pub environment: BTreeMap<String, String>,
    pub refresh_environment: bool,
    pub shell_integration: bool,
    pub command_history: bool,
    pub command_status_strip: bool,
    pub detect_progress: bool,
    pub suggest_corrections: bool,
    pub offer_nested_integration: bool,
    pub nested_integration_exclusions: Vec<String>,
    pub grapheme_clusters: GraphemeClusters,
    pub click_moves_cursor: bool,
    pub sticky_command: bool,
    pub new_output_chip: bool,
    pub identification: Identification,
    pub search_options: SearchOptions,
    pub recover_tabs: bool,
    pub remember_closed_tabs: bool,
    pub undo_close_seconds: u32,
    pub bundled_console: bool,
    pub persistent_sessions: bool,
    pub open_on_start: bool,
    pub confirm_close: bool,
    pub close_window_with_last_tab: bool,
    pub recent_profiles: usize,
}

impl Default for Terminal {
    fn default() -> Self {
        let mut terminal = Self {
            header_user_vars: Vec::new(),
            font: "monospace".into(),
            font_stretch: "normal".into(),
            font_bold: String::new(),
            font_italic: String::new(),
            font_bold_italic: String::new(),
            font_ranges: Vec::new(),
            font_weight: 400,
            font_weight_bold: 700,
            fallback_font: String::new(),
            ligatures: false,
            minimum_contrast_ratio: 4.5,
            font_size: 14.0,
            line_padding: 0.0,
            padding_top: 6.0,
            padding_bottom: 6.0,
            padding_right: 6.0,
            padding_left: 6.0,
            scrollback_lines: 25_000,
            archive_history_mb: 0,
            images: true,
            image_file_transfer: Default::default(),
            multiplexer_integration: true,
            images_memory_mb: 320,
            cursor: CursorStyle::Block,
            cursor_blink: true,
            cursor_blink_style: CursorBlinkStyle::Step,
            alt_is_meta: true,
            copy_on_select: true,
            copy_as_html: false,
            right_click: RightClick::Clipboard,
            link_modifier: LinkModifier::None,
            link_tooltip: true,
            paste_on_middle_click: false,
            bracketed_paste: true,
            paste_raw_controls: false,
            trim_whitespace_on_paste: true,
            paste_newlines_as_spaces: false,
            warn_on_multiline_paste: true,
            large_paste_warning_kib: 5,
            clipboard_write: ClipboardWrite::Allow,
            clipboard_read: ClipboardRead::Ask,
            sudo_passwords: true,
            bell: Bell::Visual,
            bell_attention: true,
            draw_bold_text_in_bright_colors: true,
            word_separator: " ()[]{}'\"".into(),
            open_files_in_viewer: false,
            file_editor: String::new(),
            scroll_on_input: true,
            profile: String::new(),
            environment: BTreeMap::new(),
            refresh_environment: true,
            shell_integration: true,
            command_history: true,
            command_status_strip: true,
            detect_progress: true,
            suggest_corrections: true,
            offer_nested_integration: true,
            nested_integration_exclusions: Vec::new(),
            grapheme_clusters: GraphemeClusters::Auto,
            click_moves_cursor: true,
            sticky_command: true,
            new_output_chip: true,
            identification: Identification::Aster,
            search_options: SearchOptions::default(),
            recover_tabs: true,
            remember_closed_tabs: false,
            undo_close_seconds: 10,
            bundled_console: true,
            persistent_sessions: false,
            open_on_start: true,
            confirm_close: true,
            close_window_with_last_tab: false,
            recent_profiles: 3,
        };
        crate::config_defaults::apply_os_defaults(&mut terminal);
        terminal
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResizeOverlay { Off, #[default] On }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StartState { #[default] Normal, Maximized, FullScreen }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Power {
    pub keep_awake_commands: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Window {
    pub resize_overlay: ResizeOverlay,
    pub columns: u16,
    pub rows: u16,
    pub start_state: StartState,
    pub remember_geometry: bool,
}

impl Default for Window {
    fn default() -> Self {
        Self { resize_overlay: ResizeOverlay::On, columns: 0, rows: 0, start_state: StartState::Normal, remember_geometry: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Mouse {
    pub hide_while_typing: bool,
    pub wheel_lines: u32,
}

impl Default for Mouse {
    fn default() -> Self { Self { hide_while_typing: true, wheel_lines: 3 } }
}

impl Mouse {
    pub fn wheel_lines(self) -> u32 { self.wheel_lines.clamp(1, 20) }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Panes {
    pub resize_step: f32,
    pub focus_follows_mouse: bool,
}

impl Default for Panes {
    fn default() -> Self {
        Self { resize_step: 0.1, focus_follows_mouse: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Notifications {
    pub from_programs: ProgramNotifications,
    pub command_finished: bool,
    pub long_command_seconds: u32,
    pub activity: bool,
    pub activity_silence_seconds: u32,
}

impl Default for Notifications {
    fn default() -> Self {
        Self { from_programs: ProgramNotifications::default(), command_finished: false, long_command_seconds: 0, activity: false, activity_silence_seconds: 10 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProgramNotifications {
    Off,
    #[default]
    WhenNotFocused,
    Always,
}

impl Panes {
    pub fn resize_step(self) -> f32 {
        if self.resize_step.is_nan() { Self::default().resize_step } else { self.resize_step.clamp(0.1, 0.9) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TabBar {
    #[default]
    Always,
    Auto,
    Never,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowFrame {
    #[default]
    Custom,
    System,
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TabWidth {
    #[default]
    Fit,
    Fixed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TabBarPosition {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Animations {
    #[default]
    System,
    On,
    Off,
}

impl Animations {
    pub fn enabled(self, system: bool) -> bool {
        match self {
            Self::System => system,
            Self::On => true,
            Self::Off => false,
        }
    }
}

impl<'de> Deserialize<'de> for Animations {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Value {
            Flag(bool),
            Mode(String),
        }
        match Value::deserialize(deserializer)? {
            Value::Flag(true) => Ok(Self::System),
            Value::Flag(false) => Ok(Self::Off),
            Value::Mode(mode) => match mode.to_ascii_lowercase().as_str() {
                "system" => Ok(Self::System),
                "on" => Ok(Self::On),
                "off" => Ok(Self::Off),
                _ => Err(serde::de::Error::unknown_variant(&mode, &["system", "on", "off"])),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Appearance {
    pub software_rendering: bool,
    pub window_frame: WindowFrame,
    pub color_scheme_mode: SchemeMode,
    pub color_scheme: String,
    pub light_color_scheme: String,
    pub cycle_tabs: bool,
    pub animations: Animations,
    pub tray: bool,
    pub ui_font: String,
    pub ui_from_scheme: bool,
    pub background_image: String,
    pub background_image_opacity: f32,
    pub background_image_fit: crate::background::Fit,
    pub density: f32,
    pub opacity: f32,
    pub background_blur: f32,
    pub backdrop: Backdrop,
    pub dock: Dock,
    pub dock_fill: f32,
    pub dock_space: f32,
    pub dock_always_on_top: bool,
    pub dock_hide_on_blur: bool,
    pub global_hotkey: String,
    pub language: String,
    pub tab_bar: TabBar,
    pub tab_index: bool,
    pub tab_icon: bool,
    pub pane_titles: bool,
    pub profile_sidebar: bool,
    pub profile_sidebar_width: f32,
    pub tab_close_buttons: bool,
    pub tab_menu_button: bool,
    pub tabs_in_fullscreen: bool,
    pub tab_width: TabWidth,
    pub tab_bar_position: TabBarPosition,
    pub mru_tabs: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            software_rendering: false,
            window_frame: WindowFrame::Custom,
            color_scheme_mode: SchemeMode::Dark,
            color_scheme: "Aster Dark".into(),
            light_color_scheme: "Aster Light".into(),
            cycle_tabs: true,
            animations: Animations::System,
            tray: false,
            ui_font: String::new(),
            ui_from_scheme: true,
            background_image: String::new(),
            background_image_opacity: 0.25,
            background_image_fit: Default::default(),
            density: 1.0,
            opacity: 1.0,
            background_blur: 0.0,
            backdrop: Backdrop::None,
            dock: Dock::Off,
            dock_fill: 0.5,
            dock_space: 1.0,
            dock_always_on_top: true,
            dock_hide_on_blur: false,
            global_hotkey: "Ctrl-`".into(),
            language: "auto".into(),
            tab_bar: TabBar::Always,
            tab_index: false,
            tab_icon: true,
            pane_titles: false,
            profile_sidebar: false,
            profile_sidebar_width: crate::profile_sidebar::DEFAULT_WIDTH,
            tab_close_buttons: true,
            tab_menu_button: true,
            tabs_in_fullscreen: false,
            tab_width: TabWidth::Fit,
            tab_bar_position: TabBarPosition::Top,
            mru_tabs: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
pub struct CustomScheme {
    pub name: String,
    pub foreground: String,
    pub background: String,
    pub cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_text: Option<String>,
    pub colors: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
pub struct System {
    pub explorer_menu: bool,
    pub autostart: bool,
    pub url_scheme: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Updates {
    pub check_automatically: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct BuiltinProfiles {
    pub show: bool,
    pub shells: bool,
    pub wsl: bool,
    pub vs_dev_prompt: bool,
    pub serial_ports: bool,
    pub containers: bool,
    pub ssh_config: bool,
    pub ssh_profiles_file: bool,
    pub profile_files: bool,
    pub extensions: bool,
}

impl Default for BuiltinProfiles {
    fn default() -> Self {
        Self { show: true, shells: true, wsl: true, vs_dev_prompt: true, serial_ports: true, containers: true, ssh_config: true, ssh_profiles_file: true, profile_files: true, extensions: true }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Picker {
    pub quick_connect: crate::quick_connect::Provider,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub new_tab_menu: Vec<String>,
}

impl Default for Updates {
    fn default() -> Self {
        Self { check_automatically: true }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Vault {
    pub sealed: String,
    pub remember_minutes: u32,
    pub encrypt_config: bool,
}

impl Default for Vault {
    fn default() -> Self {
        Self { sealed: String::new(), remember_minutes: 15, encrypt_config: false }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
pub struct Palette {
    pub hidden_commands: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Snippet {
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Colors {
    pub generate_256: bool,
    pub harmonious: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Accessibility {
    pub announce_output: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct QuickSelect {
    pub patterns: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MaskSecrets {
    #[default]
    Off,
    ScreenAndCopies,
    CopiesAndExports,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Privacy {
    pub mask_secrets: MaskSecrets,
    pub secret_patterns: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Font {
    pub faint_opacity: f32,
    pub features: Vec<String>,
    pub variations: BTreeMap<String, f32>,
    pub fit_icons: bool,
    pub blending: Blending,
    pub thicken: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Clipboard { pub paste_images: bool }

impl Default for Clipboard {
    fn default() -> Self { Self { paste_images: true } }
}

impl Default for Font {
    fn default() -> Self { Self { faint_opacity: 0.6, features: Vec::new(), variations: BTreeMap::new(), fit_icons: true, blending: Blending::default(), thicken: false } }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Blending { #[default] LinearWithCorrection, Linear, Classic }

impl Font {
    pub fn text_blend(&self) -> aster_gfx::text_blend::TextBlend {
        use aster_gfx::text_blend;
        let mode = match self.blending {
            Blending::LinearWithCorrection => text_blend::Blending::Corrected,
            Blending::Linear => text_blend::Blending::Linear,
            Blending::Classic => text_blend::Blending::Classic,
        };
        text_blend::TextBlend { mode, thicken: self.thicken }
    }
}

impl Privacy {
    pub fn patterns(&self) -> Option<std::sync::Arc<crate::secret_mask::Patterns>> {
        (self.mask_secrets != MaskSecrets::Off).then(|| std::sync::Arc::new(crate::secret_mask::Patterns::compile(&self.secret_patterns).0))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Extensions {
    pub index_url: String,
    pub disabled: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Config {
    pub clipboard: Clipboard,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tab_rules: Vec<crate::tab_rules::Rule>,
    pub tab_rules_override_profile: bool,
    pub font: Font,
    pub privacy: Privacy,
    pub logging: crate::logging::Settings,
    pub accessibility: Accessibility,
    pub quick_select: QuickSelect,
    #[serde(skip)]
    pub version: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    #[serde(skip)]
    pub included: Vec<IncludedFile>,
    #[serde(skip)]
    pub layers: Option<std::sync::Arc<crate::config_layers::Layers>>,
    pub palette: Palette,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub snippets: BTreeMap<String, Snippet>,
    pub terminal: Terminal,
    pub appearance: Appearance,
    pub colors: Colors,
    pub panes: Panes,
    pub mouse: Mouse,
    pub window: Window,
    pub power: Power,
    pub notifications: Notifications,
    pub dock: DockSettings,
    pub vault: Vault,
    pub sync: crate::sync::Preferences,
    pub ssh: Ssh,
    pub system: System,
    pub updates: Updates,
    pub extensions: Extensions,
    pub picker: Picker,
    pub key_tables: BTreeMap<String, crate::key_tables::KeyTable>,
    pub hotkeys: crate::mouse_bindings::Hotkeys,
    pub profiles: Vec<Profile>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden_profiles: Vec<String>,
    pub builtin_profiles: BuiltinProfiles,
    pub color_schemes: Vec<CustomScheme>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<ProfileGroup>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub profile_defaults: BTreeMap<String, ProfileDefaults>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub highlights: Vec<crate::highlights::HighlightRule>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub macros: Vec<crate::macros::Macro>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub env_sets: Vec<crate::env_sets::Set>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub snapshots: Vec<crate::snapshots::WindowSnapshot>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IncludedFile {
    pub name: String,
    pub table: toml::Table,
}

impl IncludedFile {
    pub fn parse(name: &str, text: &str) -> Result<Self, String> {
        let mut table: toml::Table = toml::from_str(text).map_err(|e| format!("{name}: {}", format_error(text, e)))?;
        table.remove("include");
        let version = match table.remove("version") {
            Some(value) => value.as_integer().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| format!("{name}: {}", crate::i18n::t("The config version must be a nonnegative integer")))?,
            None => 0,
        };
        let mut table = crate::config_layers::normalize(table, version);
        table.remove("version");
        Ok(Self { name: name.to_owned(), table })
    }
}

pub fn merge_tables(base: &mut toml::Table, top: &toml::Table) {
    for (key, value) in top {
        match (base.get_mut(key), value) {
            (Some(toml::Value::Table(base)), toml::Value::Table(top)) => merge_tables(base, top),
            _ => {
                base.insert(key.clone(), value.clone());
            }
        }
    }
}

pub fn include_names(text: &str) -> Vec<String> {
    toml::from_str::<toml::Table>(text).ok().and_then(|table| table.get(crate::config_layers::SYSTEM).and_then(|v| v.get("include")).or_else(|| table.get("include")).and_then(toml::Value::as_array).cloned())
        .map(|items| items.iter().filter_map(toml::Value::as_str).map(str::to_owned).filter(|name| !name.trim().is_empty()).collect())
        .unwrap_or_default()
}

impl Default for Config {
    fn default() -> Self {
        let terminal = Terminal::default();
        let appearance = Appearance::default();
        let system = System::default();
        Self {
            version: crate::config_schema::CURRENT,
            include: Vec::new(),
            included: Vec::new(),
            layers: None,
            tab_rules: Vec::new(),
            tab_rules_override_profile: true,
            highlights: Vec::new(),
            accessibility: Default::default(),
            privacy: Default::default(),
            logging: Default::default(),
            clipboard: Default::default(),
            font: Default::default(),
            quick_select: QuickSelect::default(),
            macros: Vec::new(),
            env_sets: Vec::new(),
            snapshots: Vec::new(),
            terminal,
            appearance,
            colors: Colors::default(),
            panes: Panes::default(),
            mouse: Mouse::default(),
            window: Window::default(),
            power: Power::default(),
            notifications: Notifications::default(),
            dock: DockSettings::default(),
            vault: Vault::default(),
            sync: crate::sync::Preferences::default(),
            ssh: Ssh::default(),
            system,
            updates: Updates::default(),
            extensions: Extensions::default(),
            picker: Picker::default(),
            palette: Palette::default(),
            snippets: BTreeMap::new(),
            key_tables: BTreeMap::new(),
            hotkeys: Default::default(),
            profiles: Vec::new(),
            hidden_profiles: Vec::new(),
            builtin_profiles: BuiltinProfiles::default(),
            color_schemes: Vec::new(),
            groups: Vec::new(),
            profile_defaults: BTreeMap::new(),
        }
    }
}

fn format_error(text: &str, e: toml::de::Error) -> String {
    let Some(prefix) = e.span().and_then(|span| text.get(..span.start)) else { return e.message().to_owned() };
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let column = prefix.rsplit('\n').next().unwrap_or_default().chars().count() + 1;
    crate::i18n::tf("Line {line}, column {column}: {error}", &[("line", &line.to_string()), ("column", &column.to_string()), ("error", e.message())])
}

pub(crate) const MAX_SCROLLBACK_LINES: usize = 1_000_000;

pub const SCHEMA_VERSION: u32 = crate::config_schema::CURRENT;

impl Config {
    pub(crate) fn profile_in_picker(&self, profile: &Profile) -> bool {
        !self.profile_hidden(profile)
    }

    pub fn profile_hidden(&self, profile: &Profile) -> bool {
        if let Some(source) = crate::builtin_sources::BuiltinSource::of(profile) {
            !self.builtin_profiles.show || !source.enabled(&self.builtin_profiles) || self.hidden_profiles.contains(&profile.id)
        } else {
            profile.hidden
        }
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        Self::parse_with(text, Vec::new())
    }

    pub fn parse_with(text: &str, included: Vec<IncludedFile>) -> Result<Config, String> {
        let value: toml::Value = toml::from_str(text).map_err(|e| format_error(text, e))?;
        Self::from_document(text, value, included)
    }

    pub(crate) fn from_value(text: &str, value: toml::Value) -> Result<Config, String> {
        Self::from_document(text, value, Vec::new())
    }

    fn from_document(text: &str, mut value: toml::Value, included: Vec<IncludedFile>) -> Result<Config, String> {
        let from = crate::config_schema::version(&value).ok_or_else(|| crate::i18n::t("The config version must be a nonnegative integer").to_owned())?;
        if included.is_empty() && value.get("windows").is_none() && value.get("linux").is_none() {
            let mut config = Self::decode(text, value.clone())?;
            if let toml::Value::Table(main) = value { config.keep_source(crate::config_layers::normalize(main, from), toml::Table::new(), false)?; }
            return Ok(config);
        }
        if let Some(main) = value.as_table_mut() {
            *main = crate::config_layers::normalize(std::mem::take(main), from);
        }
        let mut merged = toml::Table::new();
        for file in &included {
            merge_tables(&mut merged, &file.table);
        }
        if let toml::Value::Table(main) = &value {
            merge_tables(&mut merged, main);
        }
        let layered = merged.contains_key("windows") || merged.contains_key("linux");
        let active = crate::config_layers::apply(&mut merged, crate::config_layers::SYSTEM)?;
        let mut config = Self::decode(text, toml::Value::Table(merged))?;
        config.included = included;
        if let toml::Value::Table(main) = value { config.keep_source(main, active, layered)?; }
        Ok(config)
    }

    fn keep_source(&mut self, mut main: toml::Table, active: toml::Table, layered: bool) -> Result<(), String> {
        main.remove("version");
        if layered || !self.read_only() && crate::config_defaults::overrides(self).map_err(|e| e.to_string())? != main {
            self.layers = Some(std::sync::Arc::new(crate::config_layers::Layers::new(main, active, self)?));
        }
        Ok(())
    }

    fn decode(text: &str, value: toml::Value) -> Result<Config, String> {
        use crate::config_schema::{decode_newer, migrate, version, CURRENT};
        let from = version(&value).ok_or_else(|| crate::i18n::t("The config version must be a nonnegative integer").to_owned())?;
        let mut config = if from > CURRENT {
            decode_newer(value)
        } else {
            migrate(value, from).try_into::<Self>().map_err(|e| {
                toml::from_str::<Self>(text).err().map_or_else(|| e.message().to_owned(), |e| format_error(text, e))
            })?
        };
        config.normalize_geometry();
        config.version = from.max(CURRENT);
        Ok(config)
    }

    pub(crate) fn normalize_geometry(&mut self) {
        fn finite(value: &mut f32, default: f32, min: f32, max: f32) {
            *value = if value.is_finite() { value.clamp(min, max) } else { default };
        }
        let terminal = &mut self.terminal;
        let defaults = Terminal::default();
        finite(&mut terminal.font_size, defaults.font_size, 6.0, 48.0);
        finite(&mut terminal.minimum_contrast_ratio, defaults.minimum_contrast_ratio, 1.0, 21.0);
        finite(&mut terminal.line_padding, defaults.line_padding, 0.0, 20.0);
        for padding in [&mut terminal.padding_left, &mut terminal.padding_right, &mut terminal.padding_top, &mut terminal.padding_bottom] {
            finite(padding, defaults.padding_left, 0.0, 64.0);
        }
        terminal.scrollback_lines = terminal.scrollback_lines.min(MAX_SCROLLBACK_LINES);
        let appearance = &mut self.appearance;
        let defaults = Appearance::default();
        finite(&mut appearance.density, defaults.density, 0.6, 1.4);
        finite(&mut appearance.opacity, defaults.opacity, 0.2, 1.0);
        finite(&mut appearance.background_image_opacity, defaults.background_image_opacity, 0.0, 1.0);
        finite(&mut appearance.background_blur, defaults.background_blur, 0.0, 1.0);
        finite(&mut appearance.dock_fill, defaults.dock_fill, 0.1, 1.0);
        finite(&mut appearance.dock_space, defaults.dock_space, 0.1, 1.0);
        finite(&mut appearance.profile_sidebar_width, defaults.profile_sidebar_width, crate::profile_sidebar::MIN_WIDTH, crate::profile_sidebar::MAX_WIDTH);
        self.panes.resize_step = self.panes.resize_step();
        finite(&mut self.font.faint_opacity, Font::default().faint_opacity, 0.0, 1.0);
        self.font.variations.retain(|_, value| value.is_finite());
    }

    pub fn read_only(&self) -> bool {
        self.version > crate::config_schema::CURRENT
    }

    pub fn read_only_message(&self) -> String {
        crate::i18n::tf("Config version {version} is newer. Settings are read-only.", &[("version", &self.version.to_string())])
    }

    pub fn replace_vault_seal(text: &str, sealed: &str) -> Option<String> {
        crate::config_schema::replace_vault_seal(text, sealed)
    }

    pub fn to_text(&self) -> String {
        crate::config_defaults::overrides(self).and_then(|table| toml::to_string_pretty(&table))
            .map(|text| self.versioned_text(&text)).unwrap_or_default()
    }

    pub fn defaults_text() -> String {
        let defaults = Self::default();
        toml::to_string_pretty(&defaults).map(|text| defaults.versioned_text(&text)).unwrap_or_default()
    }

    fn versioned_text(&self, body: &str) -> String {
        if body.is_empty() { format!("version = {}\n", self.version) } else { format!("version = {}\n\n{body}", self.version) }
    }
}

#[cfg(test)]
#[path = "../test/config.rs"]
mod tests;
