use crate::vault_settings::{AfterUnlock, DialogKind, VaultDialog};
use crate::app::{App, Drag, Effect};
use crate::config::Config;
use crate::i18n::{t, tf};
use crate::input::{Key, Mods};
use crate::keymap::{format_binding, Action, Chord};
use crate::profiles_page::{self, GroupEditor, Header, TreeKind, TreeRow};
use crate::profiles_page::editor::ProfileEditor;
use crate::settings_colors::{SchemeBar, SchemeTab};
use crate::settings_search::{fold_query, found, item_matches, match_rank, shortcut_rank};
use std::collections::BTreeSet;
use crate::shortcut_capture::{Capture, Target, Outcome as CaptureOutcome};
use aster_gfx::render::Rect;
use toml::Value;

#[cfg(test)]
std::thread_local!(pub(crate) static LIST_WORK: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) });

#[cfg(test)]
pub(crate) fn record_list_work(layouts: usize, measurements: usize) {
    LIST_WORK.with(|work| {
        let (rows, texts) = work.get();
        work.set((rows + layouts, texts + measurements));
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    Toggle,
    Choice(&'static [(&'static str, &'static str)]),
    Schemes,
    Profiles,
    Number { min: f64, max: f64, step: f64 },
    Percent { min: f64, max: f64, step: f64 },
    Color,
    Text,
    StringList,
    Table,
    Font { monospace: bool },
    Run { action: &'static Action, label: &'static str },
    ReadOnly(Info),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Info {
    ConfigPath,
    ConfigStatus,
    SshProfiles,
    SyncStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Os { Windows, Linux }

impl Default for Os {
    fn default() -> Self {
        if cfg!(windows) { Self::Windows } else { Self::Linux }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setting {
    os: Option<Os>,
    pub section: &'static str,
    pub key: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub details: Option<&'static str>,
    pub control: Control,
    pub restart: bool,
}

const fn item(section: &'static str, key: &'static str, label: &'static str, hint: &'static str, control: Control) -> Setting {
    Setting { section, key, label, hint, control, restart: false, os: None, details: None }
}

impl Setting {
    const fn details(self, text: &'static str) -> Self { Self { details: Some(text), ..self } }
    const fn only(self, os: Os) -> Self { Self { os: Some(os), ..self } }

    #[cfg(test)]
    pub(crate) fn for_this_os(&self) -> bool {
        self.os.is_none_or(|required| required == Os::default())
    }

    fn supported(&self, os: Os, tray: bool) -> bool {
        self.os.is_none_or(|required| required == os) && (self.key != "appearance.tray" || tray)
    }
}

const fn restart(setting: Setting) -> Setting {
    Setting { restart: true, ..setting }
}

#[derive(Default)]
pub(crate) struct SettingTip {
    target: Option<usize>,
    pub due: Option<std::time::Instant>,
}

impl SettingTip {
    pub fn track(&mut self, hot: Option<usize>, now: std::time::Instant) -> Option<&'static str> {
        let target = hot.filter(|&i| SETTINGS.get(i).is_some_and(|s| s.details.is_some()));
        if self.target != target {
            self.target = target;
            self.due = target.map(|_| now + std::time::Duration::from_millis(1200));
        }
        if self.due.is_some() { return None; }
        SETTINGS[target?].details.map(t)
    }

    pub fn reveal(&mut self, now: std::time::Instant) -> bool {
        self.due.take_if(|due| now >= *due).is_some()
    }
}

#[derive(Clone, PartialEq)]
pub struct RestartSettings(Vec<Option<Value>>);

impl RestartSettings {
    pub fn from_config(config: &Config) -> Self {
        let mut values = ConfigValues::new(config);
        Self(SETTINGS.iter().filter(|s| s.restart).map(|s| values.get(s.key).map(std::borrow::Cow::into_owned)).collect())
    }
}

impl Control {
    pub(crate) fn number(self) -> Option<(f64, f64, f64)> {
        match self {
            Self::Number { min, max, step } | Self::Percent { min, max, step } => Some((min, max, step)),
            _ => None,
        }
    }
}

impl Control {
    pub(crate) fn dropdown(self) -> bool {
        self.number().is_some() || matches!(self, Self::Choice(_) | Self::Schemes | Self::Profiles)
    }

    pub(crate) fn external(self) -> bool {
        matches!(self, Self::Run { action: Action::ReportProblem | Action::OpenRepository | Action::WhatsNew | Action::HelpTranslate, .. })
    }

    pub(crate) fn whole_card(self) -> bool {
        matches!(self, Self::Toggle | Self::Run { .. })
    }
}

pub(crate) fn setting_icon(setting: &Setting) -> &'static str {
    match setting.key {
        "appearance.tab-menu-button" => "\u{E700}",
        "appearance.background-image-opacity" | "appearance.light-color-scheme" => "\u{E706}",
        "font.thicken" => "\u{E70F}",
        "action.install-launcher" => "\u{E710}",
        "terminal.close-window-with-last-tab" => "\u{E711}",
        "terminal.sticky-command" | "appearance.dock-always-on-top" => "\u{E718}",
        "extensions.index-url" | "terminal.link-modifier" | "terminal.ligatures" | "sync.url" | "ssh.share-connections" | "system.url-scheme" => "\u{E71B}",
        "terminal.nested-integration-exclusions" | "tab-rules-override-profile" => "\u{E71C}",
        "picker.quick-connect" => "\u{E721}",
        "terminal.padding-right" => "\u{E72A}",
        "terminal.padding-left" => "\u{E72B}",
        "terminal.refresh-environment" | "updates.check-automatically" => "\u{E72C}",
        "ssh.forward-agent" => "\u{E72D}",
        "terminal.image-file-transfer" | "privacy.mask-secrets" | "vault.encrypt-config" | "sync.parts.vault" | "ssh.windows-agent" => "\u{E72E}",
        "appearance.window-frame" => "\u{E737}",
        "terminal.suggest-corrections" | "notifications.command-finished" => "\u{E73E}",
        "appearance.tabs-in-fullscreen" | "appearance.background-image-fit" => "\u{E73F}",
        "window.resize-overlay" | "appearance.dock-fill" | "terminal.font-stretch" => "\u{E740}",
        "appearance.tab-bar-position" => "\u{E745}",
        "terminal.new-output-chip" | "terminal.clipboard-write" | "terminal.padding-top" => "\u{E74A}",
        "action.remove-launcher" => "\u{E74D}",
        "window.remember-geometry" => "\u{E74E}",
        "ssh.clear-after-connect" => "\u{E750}",
        "terminal.paste-newlines-as-spaces" => "\u{E751}",
        "terminal.profile" | "terminal.shell-integration" | "sync.parts.terminal" | "action.set-default-terminal" => "\u{E756}",
        "appearance.dock" => "\u{E759}",
        "key-tables" | "builtin-profiles.serial-ports" | "terminal.alt-is-meta" | "terminal.bracketed-paste" | "appearance.ui-font" | "appearance.global-hotkey" | "sync.parts.shortcuts" => "\u{E765}",
        "accessibility.announce-output" => "\u{E767}",
        "terminal.open-on-start" => "\u{E768}",
        "appearance.profile-sidebar-width" => "\u{E76C}",
        "terminal.font-ranges" | "appearance.language" => "\u{E774}",
        "terminal.recover-tabs" | "action.restore-default-terminal" | "action.show-default-config" => "\u{E777}",
        "sync.parts.profiles" | "action.install-for-user" => "\u{E77A}",
        "terminal.paste-on-middle-click" => "\u{E77F}",
        "terminal.bell-attention" => "\u{E781}",
        "window.columns" => "\u{E784}",
        "appearance.ui-from-scheme" | "appearance.color-scheme" | "sync.parts.appearance" => "\u{E790}",
        "terminal.minimum-contrast-ratio" | "appearance.opacity" | "appearance.color-scheme-mode" => "\u{E793}",
        "font.fit-icons" | "panes.resize-step" | "appearance.dock-space" => "\u{E799}",
        "terminal.undo-close-seconds" => "\u{E7A7}",
        "terminal.cursor-blink" => "\u{E7B3}",
        "builtin-profiles.containers" | "terminal.archive-history-mb" => "\u{E7B8}",
        "terminal.confirm-close" | "terminal.warn-on-multiline-paste" | "ssh.warn-on-close" | "action.report-problem" => "\u{E7BA}",
        "terminal.remember-closed-tabs" | "appearance.tab-bar" => "\u{E7C4}",
        "terminal.persistent-sessions" | "power.keep-awake-commands" | "system.autostart" => "\u{E7E8}",
        "ssh.verify-host-keys" => "\u{E7EF}",
        "appearance.tray" | "dock.screen" | "ssh.x11-display" => "\u{E7F4}",
        "terminal.recent-profiles" | "terminal.command-history" | "appearance.mru-tabs" => "\u{E81C}",
        "font.blending" | "appearance.background-blur" | "colors.harmonious" => "\u{E81E}",
        "notifications.activity-silence-seconds" | "vault.remember-minutes" => "\u{E823}",
        "palette.hidden-commands" | "mouse.hide-while-typing" | "appearance.dock-hide-on-blur" => "\u{E890}",
        "appearance.cycle-tabs" | "sync.automatic" | "action.check-for-updates" => "\u{E895}",
        "terminal.scroll-on-input" | "terminal.clipboard-read" | "terminal.padding-bottom" | "action.import-terminal-settings" => "\u{E896}",
        "appearance.profile-sidebar" => "\u{E8A0}",
        "builtin-profiles.profile-files" | "terminal.open-files-in-viewer" | "action.open-config-file" | "info.config-path" => "\u{E8A5}",
        "terminal.offer-nested-integration" => "\u{E8A7}",
        "builtin-profiles.wsl" | "terminal.multiplexer-integration" | "colors.generate-256" => "\u{E8A9}",
        "appearance.tab-width" => "\u{E8AB}",
        "logging.file-name" | "terminal.file-editor" | "terminal.search-options.whole-word" | "terminal.cursor" | "appearance.pane-titles" | "action.edit-config" => "\u{E8AC}",
        "terminal.command-status-strip" | "quick-select.patterns" | "appearance.tab-icon" => "\u{E8B3}",
        "builtin-profiles.extensions" | "logging.folder" | "sync.folder" | "action.open-config-folder" => "\u{E8B7}",
        "appearance.tab-close-buttons" => "\u{E8BB}",
        "action.help-translate" => "\u{E8C1}",
        "terminal.trim-whitespace-on-paste" => "\u{E8C6}",
        "terminal.copy-on-select" => "\u{E8C8}",
        "mouse.wheel-lines" | "terminal.line-padding" => "\u{E8CB}",
        "terminal.font-weight-bold" => "\u{E8D1}",
        "terminal.search-options.case-sensitive" | "terminal.font" => "\u{E8D2}",
        "builtin-profiles.ssh-profiles-file" | "terminal.sudo-passwords" | "ssh.remember-passwords" => "\u{E8D7}",
        "terminal.font-italic" => "\u{E8DB}",
        "terminal.draw-bold-text-in-bright-colors" | "terminal.font-bold" => "\u{E8DD}",
        "window.rows" | "system.explorer-menu" => "\u{E8DE}",
        "terminal.word-separator" => "\u{E8E4}",
        "terminal.font-bold-italic" => "\u{E8E7}",
        "terminal.font-size" => "\u{E8E9}",
        "terminal.set-comspec" | "sync.name" | "ssh.agent-pipe" | "action.open-repository" => "\u{E8EC}",
        "terminal.bundled-console" | "terminal.fallback-font" | "sync.repository" => "\u{E8F1}",
        "notifications.from-programs" | "action.whats-new" => "\u{E8F2}",
        "builtin-profiles.shells" | "action.start-menu-shortcut" => "\u{E8FC}",
        "builtin-profiles.show" | "terminal.scrollback-lines" | "appearance.tab-index" => "\u{E8FD}",
        "notifications.long-command-seconds" => "\u{E916}",
        "terminal.images" | "clipboard.paste-images" | "appearance.background-image" | "appearance.backdrop" => "\u{E91B}",
        "window.start-state" => "\u{E922}",
        "builtin-profiles.vs-dev-prompt" | "terminal.env" | "terminal.copy-as-html" | "terminal.search-options.regex" => "\u{E943}",
        "terminal.cursor-blink-style" | "appearance.animations" => "\u{E945}",
        "terminal.identification" | "terminal.link-tooltip" | "info.sync-status" | "info.ssh-profiles" | "info.config-status" => "\u{E946}",
        "terminal.detect-progress" => "\u{E94C}",
        "terminal.images-memory-mb" | "appearance.software-rendering" => "\u{E950}",
        "terminal.click-moves-cursor" | "terminal.right-click" | "panes.focus-follows-mouse" => "\u{E962}",
        "builtin-profiles.ssh-config" | "sync.backend" | "ssh.client" => "\u{E968}",
        "action.diagnostics-report" => "\u{E9D9}",
        "terminal.font-weight" | "appearance.density" => "\u{E9E9}",
        "logging.mode" | "terminal.large-paste-warning-kib" | "action.open-log" => "\u{E9F9}",
        "terminal.bell" | "notifications.activity" => "\u{EA8F}",
        _ => "\u{E713}",
    }
}

pub(crate) const CONTROL_WIDTH: f32 = 220.0;
pub(crate) const CONTROL_HEIGHT: f32 = 32.0;
pub(crate) const TOGGLE_WIDTH: f32 = 96.0;
pub(crate) const CARD_PAD: f32 = 16.0;
pub(crate) const CARD_TEXT: f32 = 52.0;
pub(crate) const CARD_GAP: f32 = 4.0;
pub(crate) const CARD_RADIUS: f32 = 7.0;
pub(crate) const CARD_MIN_HEIGHT: f32 = 64.0;
pub(crate) const NAME_LINE: f32 = 20.0;
pub(crate) const HINT_LINE: f32 = 16.0;

pub(crate) fn control_size(control: Control, width: f32, s: f32) -> f32 {
    (control_width(control) * s).min(width * 0.45).round()
}

pub(crate) fn card_text_width(control: Option<Control>, width: f32, s: f32) -> f32 {
    let control = control.map_or(0.0, |c| control_size(c, width, s));
    let gap = if control > 0.0 { 24.0 * s } else { 0.0 };
    (width - (CARD_TEXT + CARD_PAD) * s - control - gap).max(40.0 * s)
}

pub(crate) fn card_height(names: usize, lines: usize, s: f32) -> f32 {
    let content = (2.0 * 12.0 + NAME_LINE * names as f32 + HINT_LINE * lines as f32) * s;
    content.max(CARD_MIN_HEIGHT * s).round() + (CARD_GAP * s).round()
}

pub(crate) fn color_value(text: &str) -> Option<aster_gfx::render::Color> {
    let text = text.trim().strip_prefix('#')?;
    if text.len() != 6 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(text, 16).ok().map(aster_gfx::render::Color::rgb)
}

const TERMINAL: &str = "Terminal";
const INPUT: &str = "Clipboard and mouse";
const SEARCH: &str = "Search";
const APPEARANCE: &str = "Appearance";
const WINDOW: &str = "Window";
pub(crate) const COLORS: &str = "Color scheme";
const DOCK: &str = "Docked window";
const VAULT: &str = "Vault";
pub(crate) const SYNC: &str = "Config sync";
const SSH: &str = "SSH";
pub(crate) const SYSTEM: &str = "Application";
const APPLICATION_SETTINGS: &str = "Application settings";
pub const APPLICATION_ICON: u64 = u64::MAX - 1;
pub(crate) const APPLICATION_ACTIONS: [&str; 4] = [
    "action.check-for-updates",
    "action.report-problem",
    "action.open-repository",
    "action.whats-new",
];
pub(crate) const CONFIG_FILE: &str = "Config file";

const CURSORS: &[(&str, &str)] = &[("block", "Block"), ("beam", "Beam"), ("underline", "Underline")];
const CURSOR_BLINK_STYLES: &[(&str, &str)] = &[("step", "Step"), ("smooth", "Smooth")];
const LINK_MODIFIERS: &[(&str, &str)] = &[("none", "None"), ("ctrl", "Ctrl"), ("shift", "Shift")];
const CLIPBOARD_WRITES: &[(&str, &str)] = &[("allow", "Allow"), ("ask", "Ask"), ("deny", "Deny")];
const SECRET_MASK_MODES: &[(&str, &str)] = &[("off", "Off"), ("screen-and-copies", "Mask on screen and in copies"), ("copies-and-exports", "Only in copies and exports")];
const TEXT_BLENDING: &[(&str, &str)] = &[("linear-with-correction","Linear with correction"), ("linear","Linear"), ("classic","Classic")];
const RIGHT_CLICK: &[(&str, &str)] = &[("off", "Nothing"), ("menu", "Context menu"), ("paste", "Paste"), ("clipboard", "Copy or paste")];
const ANIMATION_MODES: &[(&str, &str)] = &[("system", "Follow the system"), ("on", "On"), ("off", "Off")];
const SCHEME_MODES: &[(&str, &str)] = &[("auto", "Follow the system"), ("dark", "Always dark"), ("light", "Always light")];
const BACKGROUND_FITS: &[(&str, &str)] = &[("cover", "Cover pane"), ("contain", "Fit inside pane"), ("stretch", "Stretch to pane"), ("tile", "Tile image")];
const BELLS: &[(&str, &str)] = &[("off", "Off"), ("visual", "Flash the pane"), ("audible", "System sound")];
const IDENTIFICATION: &[(&str, &str)] = &[("aster", "Aster"), ("xterm", "Compatibility")];
const IMAGE_FILE_TRANSFER: &[(&str, &str)] = &[("off", "Off"), ("local-programs-only", "Local programs only"), ("always", "Always")];
const WINDOW_FRAMES: &[(&str, &str)] = &[("custom", "Custom title bar"), ("system", "System title bar"), ("none", "None")];
const TAB_BARS: &[(&str, &str)] = &[("always", "Always"), ("auto", "With two or more tabs"), ("never", "Never")];
const TAB_WIDTHS: &[(&str, &str)] = &[("fit", "Fit"), ("fixed", "Fixed")];
const TAB_POSITIONS: &[(&str, &str)] = &[("top", "Top"), ("bottom", "Bottom"), ("left", "Left"), ("right", "Right")];
const BACKDROPS: &[(&str, &str)] = &[("none", "None"), ("acrylic", "Acrylic"), ("mica", "Mica")];
const QUICK_CONNECT: &[(&str, &str)] = &[("ssh", "SSH"), ("telnet", "Telnet"), ("tcp", "TCP"), ("serial", "Serial port")];
const SSH_CLIENTS: &[(&str, &str)] = &[("native", "Built in"), ("system", "System OpenSSH")];
const SSH_AGENTS: &[(&str, &str)] = &[("auto", "Automatic"), ("pageant", "Pageant"), ("named-pipe", "Named pipe")];
const LANGUAGES: &[(&str, &str)] = &[("auto", "Automatic"), ("en", "English"), ("ru", "Russian")];
const EDGES: &[(&str, &str)] = &[("off", "Off"), ("top", "Top"), ("bottom", "Bottom"), ("left", "Left"), ("right", "Right")];
const SHARE: Control = Control::Percent { min: 0.1, max: 1.0, step: 0.05 };
const PADDING: Control = Control::Number { min: 0.0, max: 64.0, step: 1.0 };
const BLUR: Control = Control::Percent { min: 0.0, max: 1.0, step: if cfg!(windows) { 0.05 } else { 1.0 } };

pub const SETTINGS: &[Setting] = &[
    item(SHORTCUTS, "key-tables", "Key tables", "Named shortcut tables in inline TOML format", Control::Table),
    item(SHORTCUTS, "palette.hidden-commands", "Hidden palette commands", "Enter command IDs separated by commas or as a TOML array", Control::StringList),
    item(EXTENSIONS, "extensions.index-url", "Extension index URL", "HTTPS address of the extension catalog", Control::Text),
    item(PROFILES, "terminal.profile", "Default profile for new tabs", "Shell for new tabs and windows", Control::Profiles),
    item(PROFILES, "terminal.recent-profiles", "Recent profiles", "Number of recent profiles to show; zero hides the list", Control::Number { min: 0.0, max: 100.0, step: 1.0 }),
    item(PROFILES, "builtin-profiles.show", "Show built-in profiles", "Show built-in shells, serial ports and imported SSH hosts in lists", Control::Toggle),
    item(PROFILES, "builtin-profiles.shells", "Shells", "Include locally detected shells in profile lists", Control::Toggle),
    item(PROFILES, "builtin-profiles.wsl", "WSL", "Include installed WSL distributions in profile lists", Control::Toggle).only(Os::Windows),
    item(PROFILES, "builtin-profiles.vs-dev-prompt", "VS Developer Prompt", "Include detected developer shells in profile lists", Control::Toggle).only(Os::Windows),
    item(PROFILES, "builtin-profiles.serial-ports", "Serial ports", "Include detected serial ports in profile lists", Control::Toggle),
    item(PROFILES, "builtin-profiles.containers", "Containers", "Find running containers when opening the profile picker", Control::Toggle),
    item(PROFILES, "builtin-profiles.ssh-config", "Hosts from ~/.ssh/config", "Include hosts imported from ~/.ssh/config in profile lists", Control::Toggle),
    item(PROFILES, "builtin-profiles.ssh-profiles-file", "ssh-profiles.yaml", "Include hosts imported from ssh-profiles.yaml in profile lists", Control::Toggle),
    item(PROFILES, "builtin-profiles.profile-files", "Profile files", "Include profiles loaded from the profiles folder in lists", Control::Toggle),
    item(PROFILES, "builtin-profiles.extensions", "Extensions", "Include profiles provided by extensions in lists", Control::Toggle),
    item(PROFILES, "picker.quick-connect", "Default quick connect provider", "Protocol used when an address has no prefix", Control::Choice(QUICK_CONNECT)),
    item(TERMINAL, "terminal.images", "Terminal images", "Display images sent by terminal programs", Control::Toggle),
    item(TERMINAL, "terminal.image-file-transfer", "Image file access", "Choose which programs can load images from local files", Control::Choice(IMAGE_FILE_TRANSFER)).details("Programs can request an image by its local file path. Restrict this to local programs or disable it when viewing untrusted output."),
    item(TERMINAL, "terminal.images-memory-mb", "Image memory (MiB)", "Maximum decoded image memory per pane", Control::Number { min: 1.0, max: 4096.0, step: 1.0 }),
    item(TERMINAL, "logging.mode", "Session logging", "Save output from new sessions to a log file", Control::Choice(crate::logging::MODES)),
    item(TERMINAL, "logging.folder", "Log folder", "Leave empty to use the logs folder in the data directory", Control::Text),
    item(TERMINAL, "logging.file-name", "Log file name", "Use {profile}, {host}, {date}, {time} and {pid} in the file name", Control::Text),
    item(TERMINAL, "terminal.archive-history-mb", "Archived history (MiB)", "Compressed history per pane, zero disables archiving", Control::Number { min: 0.0, max: 1024.0, step: 1.0 }).details("Keep a compressed copy of older output after it leaves the scrollback buffer. Use this to search longer sessions. Set the limit to zero to disable the archive."),
    item(TERMINAL, "terminal.scrollback-lines", "Scrollback", "Lines kept above the screen", Control::Number { min: 0.0, max: 1_000_000.0, step: 1000.0 }).details("Choose how many lines you can scroll back in each pane. A larger buffer keeps more output available for selection and uses more memory."),
    item(TERMINAL, "terminal.draw-bold-text-in-bright-colors", "Bold text in bright colors", "Bold text uses the bright palette colors", Control::Toggle),
    item(TERMINAL, "terminal.env", "Environment variables", "Set key=value entries for all local shells", Control::Run { action: &Action::EditEnvironment, label: "Edit" }),
    item(TERMINAL, "terminal.refresh-environment", "Refresh environment", "Read the environment again for each new local session", Control::Toggle).only(Os::Windows).details("Read updated environment variables when starting a local shell. Enable this to pick up changes to search paths without restarting Aster."),
    item(TERMINAL, "terminal.command-history", "Save command history", "Keep finished shell commands for history search", Control::Toggle),
    item(TERMINAL, "terminal.suggest-corrections", "Suggest command corrections", "Offer an editable correction after a failed command", Control::Toggle).details("After a failed command, accept a suggestion to put the corrected text at the prompt. You can edit it before running it or dismiss the suggestion by typing."),
    item(TERMINAL, "terminal.offer-nested-integration", "Nested shell integration", "Offer to insert shell integration when a nested shell has no prompt marks", Control::Toggle).details("When a nested shell stops sending prompt marks, Aster can offer an integration script. Review it before running it on a remote host."),
    item(TERMINAL, "terminal.nested-integration-exclusions", "Excluded hosts", "Hosts where Aster will not offer nested shell integration", Control::StringList).details("Skip the integration offer on these hosts. Remove a host from this list to see the suggestion again."),
    item(TERMINAL, "terminal.detect-progress", "Detect progress in output", "Show percentages printed by programs on the tab and taskbar", Control::Toggle).details("Read percentages on the current output line and show progress on the tab. Turn this off if ordinary output is mistaken for progress."),
    item(TERMINAL, "terminal.command-status-strip", "Command status strip", "Mark command rows and show failures on the scrollbar", Control::Toggle).details("Use shell marks to distinguish successful commands from failures. Look for failure marks on the scrollbar to find errors in long output."),
    item(TERMINAL, "terminal.sticky-command", "Pin command while scrolling", "Show the command above its output when its prompt is out of view", Control::Toggle).details("Keep the command visible at the top when you scroll through its output. The shell must send command marks."),
    item(TERMINAL, "terminal.new-output-chip", "Show new output button", "Offer to scroll to the bottom when more output arrives", Control::Toggle),
    item(TERMINAL, "terminal.multiplexer-integration", "Multiplexer control mode", "Open remote windows and panes when a multiplexer enters control mode", Control::Toggle),
    item(TERMINAL, "terminal.shell-integration", "Shell integration", "Report commands and folders from new interactive shells", Control::Toggle).details("Let the shell mark prompts, commands and exit codes. Enable this for command navigation, output selection and completion notifications in new sessions."),
    item(TERMINAL, "terminal.click-moves-cursor", "Move input cursor on click", "Click the current shell input to move its cursor", Control::Toggle),
    item(TERMINAL, "terminal.set-comspec", "Aster environment marker", "Set ASTER=1 in new local shells and preserve COMSPEC", Control::Toggle).only(Os::Windows),
    item(TERMINAL, "terminal.identification", "Terminal identification", "Report the Aster name and version to new shells", Control::Choice(IDENTIFICATION)),
    item(TERMINAL, "terminal.recover-tabs", "Restore tabs", "Reopen tabs, splits and their folders on start", Control::Toggle),
    item(TERMINAL, "terminal.undo-close-seconds", "Undo close timeout", "Seconds to keep a closed session running for undo, zero disables undo", Control::Number { min: 0.0, max: 3600.0, step: 1.0 }).details("A closed session keeps running for this many seconds so you can undo the close. Use zero to end it immediately."),
    item(TERMINAL, "terminal.remember-closed-tabs", "Remember closed tabs", "Keep the last closed tabs with their recent output after a restart so they can be reopened", Control::Toggle).details("Keep recent output with closed tabs for reopening after a restart. Disable this when working with sensitive output."),
    item(TERMINAL, "terminal.bundled-console", "Use bundled console", "Use the console shipped with Aster for new local shells when available", Control::Toggle).only(Os::Windows),
    item(TERMINAL, "terminal.persistent-sessions", "Keep shells running when the window restarts", "Reconnect local shells after a restart or crash", Control::Toggle).details("Keep local shells alive separately from the window. Enable this to reconnect to running commands after restarting Aster."),
    item(TERMINAL, "terminal.confirm-close", "Confirm closing running programs", "Ask before closing a tab, pane or window where a program is still running", Control::Toggle),
    item(TERMINAL, "terminal.bell", "Bell", "What happens when a program rings the bell", Control::Choice(BELLS)),
    item(TERMINAL, "terminal.alt-is-meta", "Alt sends Meta", "Prefix letters typed with Alt with Escape", Control::Toggle),
    item(TERMINAL, "terminal.bell-attention", "Request attention on bell", "Flash the taskbar when an unfocused window rings", Control::Toggle),
    restart(item(TERMINAL, "terminal.open-on-start", "Open a terminal on start", "Open the default profile when no session is restored", Control::Toggle)),
    item(TERMINAL, "terminal.scroll-on-input", "Scroll on input", "Typing scrolls back to the bottom", Control::Toggle),
    item(INPUT, "clipboard.paste-images", "Paste clipboard images", "Save an image as PNG and insert its path in the terminal", Control::Toggle).details("Save a clipboard image as a local PNG file and insert the file path. A remote session may not have access to that path."),
    item(INPUT, "terminal.copy-on-select", "Copy on select", "Selected text goes to the clipboard", Control::Toggle),
    item(INPUT, "terminal.copy-as-html", "Copy as HTML", "Include text colors and bold weight when copying a selection", Control::Toggle),
    item(INPUT, "terminal.link-modifier", "Modifier for opening links", "Hold this key when clicking a link", Control::Choice(LINK_MODIFIERS)),
    item(INPUT, "terminal.link-tooltip", "Show link target", "Show the link address beside the pointer", Control::Toggle),
    item(INPUT, "quick-select.patterns", "Quick select patterns", "TOML array of regular expressions for selecting text in terminal output", Control::StringList),
    item(INPUT, "terminal.open-files-in-viewer", "Open files in viewer", "Open file paths from terminal output in a read-only tab", Control::Toggle),
    item(INPUT, "terminal.file-editor", "File editor", "Command that opens files from terminal output at their line; {path}, {line} and {column} are replaced. Empty uses the system editor.", Control::Text),
    item(INPUT, "terminal.paste-newlines-as-spaces", "Paste line breaks as spaces", "Replace each line break with a space before pasting", Control::Toggle).details("Join pasted lines into one before sending them. This is useful for commands copied from a document, but changes multiline scripts."),
    item(INPUT, "terminal.right-click", "Right click", "What the right mouse button does", Control::Choice(RIGHT_CLICK)),
    item(INPUT, "mouse.hide-while-typing", "Hide pointer while typing", "Move the mouse to show the pointer again", Control::Toggle),
    item(INPUT, "mouse.wheel-lines", "Mouse wheel speed", "Lines to scroll per wheel notch, from 1 to 20", Control::Number { min: 1.0, max: 20.0, step: 1.0 }),
    item(INPUT, "terminal.paste-on-middle-click", "Paste on middle click", if cfg!(windows) { "Paste clipboard text with the middle mouse button" } else { "Paste the primary selection with the middle mouse button" }, Control::Toggle),
    item(INPUT, "terminal.bracketed-paste", "Bracketed paste", "Programs can tell pasted text from typing", Control::Toggle).details("Wrap pasted text with markers when the running program requests them. This helps the program treat multiple lines as a single edit."),
    item(INPUT, "terminal.trim-whitespace-on-paste", "Trim pasted text", "Remove trailing whitespace from pasted text", Control::Toggle),
    item(INPUT, "terminal.warn-on-multiline-paste", "Confirm multiline paste", "Ask before pasting several lines into a program that would run each one", Control::Toggle).details("Review multiple lines before pasting into a program that could execute each line. Keep this on when copying commands from untrusted sources."),
    item(INPUT, "terminal.large-paste-warning-kib", "Warn when pasting more than", "Kilobytes. 0 turns it off. Applies to single-line text and to bracketed paste too.", Control::Number { min: 0.0, max: 10240.0, step: 1.0 }).details("Request confirmation above this size even for a single line or a paste with markers. Set zero to disable only the size check."),
    item(INPUT, "terminal.clipboard-read", "Programs may read the clipboard", "Allow a program to request clipboard text with OSC 52.", Control::Choice(&[("off", "Off"), ("ask", "Ask"), ("allow", "Allow")])).details("A program can ask for text from your system clipboard using OSC 52. Restrict access when the clipboard may contain sensitive data."),
    item(INPUT, "terminal.clipboard-write", "Programs may write the clipboard", "Applies to OSC 52 clipboard writes, including from SSH sessions. Profiles can override it.", Control::Choice(CLIPBOARD_WRITES)).details("OSC 52 lets programs replace your clipboard, including over a remote connection. Check the profile for a more specific policy."),
    item(INPUT, "privacy.mask-secrets", "Mask secrets", "Hold Ctrl while hovering to reveal a masked value", Control::Choice(SECRET_MASK_MODES)).details("Hide recognized credentials in copies and exports or also on screen. Hold Ctrl over a masked value to reveal it. Unrecognized formats can remain visible."),
    item(INPUT, "terminal.sudo-passwords", "Saved passwords at prompts", "At a sudo or other password prompt, Ctrl-Shift-Enter types a saved password or saves one that worked", Control::Toggle),
    item(INPUT, "terminal.word-separator", "Word separators", "Characters that end a word on double click", Control::Text),
    item(SEARCH, "terminal.search-options.case-sensitive", "Match case", "Search tells upper and lower case apart", Control::Toggle),
    item(SEARCH, "terminal.search-options.regex", "Regular expressions", "Search queries are regular expressions", Control::Toggle),
    item(SEARCH, "terminal.search-options.whole-word", "Whole words", "Search matches whole words only", Control::Toggle),
    item(APPEARANCE, "terminal.font", "Font", "Monospace font family for the terminal", Control::Font { monospace: true }),
    item(APPEARANCE, "terminal.font-size", "Font size", "Size in points before zoom", Control::Number { min: 6.0, max: 48.0, step: 1.0 }),
    item(APPEARANCE, "terminal.font-stretch", "Font stretch", "Width of terminal font faces", Control::Choice(&[("condensed", "Condensed"), ("semi-condensed", "Semi-condensed"), ("normal", "Normal"), ("semi-expanded", "Semi-expanded"), ("expanded", "Expanded")])),
    item(APPEARANCE, "terminal.font-bold", "Bold font family", "Family for bold terminal text, empty uses the terminal font", Control::Font { monospace: false }),
    item(APPEARANCE, "terminal.font-italic", "Italic font family", "Family for italic terminal text, empty uses the terminal font", Control::Font { monospace: false }),
    item(APPEARANCE, "terminal.font-bold-italic", "Bold italic font family", "Family for bold italic terminal text, empty uses the terminal font", Control::Font { monospace: false }),
    item(APPEARANCE, "terminal.font-ranges", "Unicode font ranges", "TOML array of ranges with start, end and family", Control::StringList),
    item(APPEARANCE, "terminal.font-weight", "Font weight", "Weight of regular terminal text", Control::Number { min: 100.0, max: 900.0, step: 100.0 }),
    item(APPEARANCE, "terminal.font-weight-bold", "Bold font weight", "Weight of bold terminal text", Control::Number { min: 100.0, max: 900.0, step: 100.0 }),
    item(APPEARANCE, "terminal.line-padding", "Line padding", "Extra pixels between lines", Control::Number { min: 0.0, max: 20.0, step: 1.0 }),
    item(APPEARANCE, "terminal.padding-top", "Text padding (top)", "Space above the terminal text", PADDING),
    item(APPEARANCE, "terminal.padding-bottom", "Text padding (bottom)", "Space below the terminal text", PADDING),
    item(APPEARANCE, "terminal.padding-right", "Text padding (right)", "Space to the right of the terminal text", PADDING),
    item(APPEARANCE, "terminal.padding-left", "Text padding (left)", "Space to the left of the terminal text", PADDING),
    item(APPEARANCE, "terminal.cursor", "Cursor shape", "Shape of the text cursor", Control::Choice(CURSORS)),
    item(APPEARANCE, "terminal.cursor-blink", "Blinking cursor", "The cursor blinks while the window has focus", Control::Toggle),
    item(APPEARANCE, "terminal.cursor-blink-style", "Cursor blink style", "Switch the cursor on and off or fade it smoothly", Control::Choice(CURSOR_BLINK_STYLES)),
    item(APPEARANCE, "accessibility.announce-output", "Announce terminal output", "Read new lines from the active pane with a screen reader", Control::Toggle),
    item(APPEARANCE, "terminal.minimum-contrast-ratio", "Minimum contrast ratio", "Adjust text color for readability; 1 disables the adjustment", Control::Number { min: 1.0, max: 21.0, step: 0.5 }).details("Adjust foreground colors that are too close to the background. Set the ratio to 1 to keep the original colors."),
    item(APPEARANCE, "appearance.ui-font", "Interface font", "Font of tabs and menus; empty uses the system font", Control::Font { monospace: false }),
    item(APPEARANCE, "appearance.ui-from-scheme", "Interface colors from the scheme", "Use the terminal scheme for tabs, settings, menus and dialogs", Control::Toggle),
    item(APPEARANCE, "terminal.fallback-font", "Fallback font", "Font to try for missing terminal characters before system fallback", Control::Font { monospace: true }),
    item(APPEARANCE, "terminal.ligatures", "Font ligatures", "Allow the terminal font to join adjacent characters", Control::Toggle).details("Use combined glyphs for character sequences supported by the font. Copying still gives you the original characters."),
    item(APPEARANCE, "font.fit-icons", "Fit icons to cells", "Center icons and allow them to extend into a following space", Control::Toggle).details("Center wide symbols in their cells and let them use an adjacent blank cell. Enable this if icons look clipped."),
    item(APPEARANCE, "font.blending", "Text blending", "Choose how glyph edges blend with the cell background", Control::Choice(TEXT_BLENDING)),
    item(APPEARANCE, "font.thicken", "Thicken text", "Increase coverage along glyph edges", Control::Toggle),
    item(APPEARANCE, "appearance.background-image", "Background image", "Path to a PNG or JPEG image", Control::Text),
    item(APPEARANCE, "appearance.background-image-opacity", "Background image opacity", "Blend the image with the terminal background", Control::Percent { min: 0.0, max: 1.0, step: 0.01 }),
    item(APPEARANCE, "appearance.background-image-fit", "Background image fit", "Choose how the image fills each pane", Control::Choice(BACKGROUND_FITS)),
    item(WINDOW, "appearance.opacity", "Opacity", "Background opacity of the terminal", Control::Percent { min: 0.2, max: 1.0, step: 0.05 }),
    item(WINDOW, "appearance.background-blur", "Background blur", "Blur behind the window when opacity is below 100%", BLUR),
    item(WINDOW, "appearance.backdrop", "Backdrop", "System material behind the window", Control::Choice(BACKDROPS)).only(Os::Windows),
    item(WINDOW, "appearance.density", "Interface density", "Scale tabs, menus, settings and padding", Control::Number { min: 0.6, max: 1.4, step: 0.1 }),
    item(WINDOW, "appearance.window-frame", "Window frame", "Choose a title bar or hide the window frame and tabs", Control::Choice(WINDOW_FRAMES)),
    item(WINDOW, "appearance.tab-bar", "Tab bar", "Ctrl-Shift-B shows or hides tabs and window buttons", Control::Choice(TAB_BARS)),
    item(WINDOW, "appearance.tab-index", "Show tab numbers", "Display the tab number before its title", Control::Toggle),
    item(WINDOW, "appearance.tab-icon", "Show tab icons", "Show a profile icon on each tab", Control::Toggle),
    item(WINDOW, "appearance.tab-close-buttons", "Show close buttons on tabs", "Show a close button on unpinned tabs", Control::Toggle),
    item(WINDOW, "appearance.tab-menu-button", "Show profile menu button", "Show the profile picker next to the new tab button", Control::Toggle),
    item(WINDOW, "tab-rules-override-profile", "Prefer tab rule colors", "Give a matching tab rule priority over the profile color", Control::Toggle),
    item(WINDOW, "appearance.pane-titles", "Always show pane titles", "Show a header even on panes without a custom name", Control::Toggle),
    item(WINDOW, "panes.resize-step", "Pane resize step", "Share of the split moved by a resize shortcut", Control::Number { min: 0.1, max: 0.9, step: 0.1 }),
    item(WINDOW, "window.resize-overlay", "Show pane size", "Show columns and rows while resizing a window or pane", Control::Choice(&[("off", "Off"), ("on", "On")])),
    item(WINDOW, "window.remember-geometry", "Remember window geometry", "Restore the last window size and state before using startup defaults", Control::Toggle).details("Restore the previous size and window state at startup. Turn this off to always use the configured columns, rows and start state."),
    item(WINDOW, "window.columns", "Initial columns", "Terminal columns at startup. Use 0 for the default width", Control::Number { min: 0.0, max: 1000.0, step: 1.0 }),
    item(WINDOW, "window.rows", "Initial rows", "Terminal rows at startup. Use 0 for the default height", Control::Number { min: 0.0, max: 500.0, step: 1.0 }),
    item(WINDOW, "window.start-state", "Initial window state", "How to open a window without saved geometry", Control::Choice(&[("normal", "Normal"), ("maximized", "Maximized"), ("full-screen", "Full screen")])),
    item(WINDOW, "power.keep-awake-commands", "Keep awake during commands", "Prevent automatic sleep while a command marked by shell integration runs", Control::Toggle).details("Prevent idle sleep from command start to completion. The shell must report both events. File transfers already prevent idle sleep."),
    item(WINDOW, "panes.focus-follows-mouse", "Focus follows the mouse", "Moving the pointer over a pane makes it the active one", Control::Toggle),
    item(WINDOW, "appearance.profile-sidebar", "Profile sidebar", "Show the profile tree next to the terminal", Control::Toggle),
    item(WINDOW, "appearance.profile-sidebar-width", "Profile sidebar width", "Width of the profile tree in logical pixels", Control::Number { min: crate::profile_sidebar::MIN_WIDTH as f64, max: crate::profile_sidebar::MAX_WIDTH as f64, step: 16.0 }),
    item(WINDOW, "appearance.tabs-in-fullscreen", "Keep the tab bar in full screen", "Use the usual tab bar visibility in full screen", Control::Toggle),
    item(WINDOW, "appearance.tab-width", "Tab width", "Choose the width of horizontal tabs", Control::Choice(TAB_WIDTHS)),
    item(WINDOW, "appearance.tab-bar-position", "Tab bar position", "Choose the edge of the window for the tab bar", Control::Choice(TAB_POSITIONS)),
    item(WINDOW, "appearance.mru-tabs", "Switch tabs in order of recent use", "Hold Ctrl and press Tab to choose a recently used tab", Control::Toggle),
    item(WINDOW, "appearance.cycle-tabs", "Cycle tabs", "Switching past the last tab wraps around", Control::Toggle),
    item(WINDOW, "appearance.animations", "Animations", "Motion in menus, dialogs, tabs and panes", Control::Choice(ANIMATION_MODES)),
    item(WINDOW, "terminal.close-window-with-last-tab", "Last tab closes the window", "Closing the only tab closes its window", Control::Toggle),
    item(WINDOW, "notifications.from-programs", "Notifications from programs", "Choose when a program can send a desktop notification", Control::Choice(&[("off", "Off"), ("when-not-focused", "When not focused"), ("always", "Always")])),
    item(WINDOW, "notifications.command-finished", "Notify when a command finishes", "Show system notifications for watched commands and finished sessions that stay open", Control::Toggle),
    item(WINDOW, "notifications.long-command-seconds", "Notify when a command runs longer than", "Seconds. 0 turns it off. Needs shell integration marks; works without arming the tab.", Control::Number { min: 0.0, max: 86400.0, step: 1.0 }).details("Notify when a command takes at least this long, without watching the tab manually. Requires shell integration. Zero disables these notifications."),
    item(WINDOW, "notifications.activity", "Notify about tab activity", "Notify once when output resumes in a background tab after a quiet period", Control::Toggle),
    item(WINDOW, "notifications.activity-silence-seconds", "Quiet period for activity notifications", "Seconds without output before new output can trigger a notification", Control::Number { min: 1.0, max: 3600.0, step: 1.0 }),
    item(WINDOW, "appearance.tray", "Notification area icon", "Keep Aster running after its last window closes", Control::Toggle),
    restart(item(WINDOW, "appearance.software-rendering", "Software rendering", "Use the CPU to draw the window after restart", Control::Toggle)),
    item(COLORS, "appearance.color-scheme-mode", "Theme", "Dark, light or the system setting", Control::Choice(SCHEME_MODES)),
    item(COLORS, "appearance.color-scheme", "Dark color scheme", "Colors of the dark theme", Control::Schemes),
    item(COLORS, "appearance.light-color-scheme", "Light color scheme", "Colors of the light theme", Control::Schemes),
    item(COLORS, "colors.generate-256", "Generate a 256-color palette", "Interpolate the extended palette from the 16 base colors", Control::Toggle),
    item(COLORS, "colors.harmonious", "Harmonious palette", "Reverse the generated palette lightness on light schemes", Control::Toggle),
    item(DOCK, "appearance.dock", "Dock to edge", "Pin the window to a screen edge", Control::Choice(EDGES)),
    item(DOCK, "dock.screen", "Dock screen", "Enter current, primary, or a monitor number starting at 1", Control::Text),
    item(DOCK, "appearance.dock-fill", "Size", "Share of the screen across the edge", SHARE),
    item(DOCK, "appearance.dock-space", "Length", "Share of the screen along the edge", SHARE),
    item(DOCK, "appearance.dock-always-on-top", "Always on top", "The docked window stays above other windows", Control::Toggle),
    item(DOCK, "appearance.dock-hide-on-blur", "Hide on focus loss", "The docked window hides when another window is activated", Control::Toggle),
    item(DOCK, "appearance.global-hotkey", "Global hotkey", "Shows and hides the window from anywhere, for example Ctrl-`", Control::Text).details("Show or hide Aster even while another window has focus. Pick a combination that is free system-wide."),
    item(VAULT, "vault.encrypt-config", "Encrypt the entire config", "Ask for the master passphrase when Aster starts", Control::Toggle),
    item(VAULT, "vault.remember-minutes", "Stay unlocked for (minutes)", "Zero asks for the master passphrase each time", Control::Number { min: 0.0, max: 1440.0, step: 1.0 }),
    item(SYNC, "sync.backend", "Sync backend", "Choose where to store configuration snapshots", Control::Choice(crate::sync_settings::BACKENDS)),
    item(SYNC, "sync.folder", "Folder path", "Existing folder that will hold the snapshots", Control::Text),
    item(SYNC, "sync.url", "HTTPS URL", "Address of the configuration snapshot", Control::Text),
    item(SYNC, "sync.repository", "Repository URL", "Remote Git repository for the snapshots", Control::Text),
    item(SYNC, "info.sync-status", "Sync status", "Connection and last sync result", Control::ReadOnly(Info::SyncStatus)),
    item(SYNC, "sync.name", "Config name", "Name to sync automatically. Uses the computer name when empty.", Control::Text),
    item(SYNC, "sync.automatic", "Sync automatically", "Sync on startup and every minute while Aster is running", Control::Toggle),
    item(SYNC, "sync.parts.shortcuts", "Keyboard shortcuts", "Include key bindings", Control::Toggle),
    item(SYNC, "sync.parts.appearance", "Appearance", "Include colors and window preferences", Control::Toggle),
    item(SYNC, "sync.parts.profiles", "Profiles", "Include profiles, groups and profile defaults", Control::Toggle),
    item(SYNC, "sync.parts.terminal", "Terminal", "Include terminal, input and SSH settings", Control::Toggle),
    item(SYNC, "sync.parts.vault", "Vault", "Include only the encrypted vault data", Control::Toggle),
    item(SSH, "ssh.client", "SSH client", "Built-in client, or the ssh program installed in the system", Control::Choice(SSH_CLIENTS)),
    item(SSH, "ssh.remember-passwords", "Offer to save passwords", "After a typed password or key passphrase works, offer to save it", Control::Toggle).details("After a successful login, Aster can offer to save the password or key passphrase. Disable this on a shared account."),
    item(SSH, "ssh.forward-agent", "Forward the SSH agent", "Let servers use your local SSH agent; ForwardAgent in ~/.ssh/config decides per host", Control::Toggle).details("Let a remote host request signatures from your local agent. Enable only for trusted hosts and check the per-host forwarding rules."),
    item(SSH, "ssh.share-connections", "Share connections", "New tabs to a host that is already open reuse its login", Control::Toggle),
    item(SSH, "ssh.warn-on-close", "Warn before closing active SSH connections", "Ask before closing a pane, tab or window with an SSH session", Control::Toggle),
    item(SSH, "ssh.verify-host-keys", "Verify host keys", "Check server keys against known hosts in the built-in client", Control::Toggle).details("Compare the server key with saved host keys on connection. Investigate an unexpected key change before trusting the new key."),
    item(SSH, "ssh.windows-agent", "SSH agent type", "Select the local agent used by the built-in SSH client", Control::Choice(SSH_AGENTS)).only(Os::Windows),
    item(SSH, "ssh.agent-pipe", "SSH agent pipe path", "Leave empty to use the default named pipe", Control::Text).only(Os::Windows),
    item(SSH, "ssh.clear-after-connect", "Clear after login", "Clear connection messages before the remote shell starts", Control::Toggle),
    item(SSH, "ssh.x11-display", "Local X11 display", "Leave empty to forward to the display in DISPLAY", Control::Text).only(Os::Linux),
    item(SSH, "info.ssh-profiles", "Connection profiles", "Hosts, authentication, port forwards and algorithms", Control::ReadOnly(Info::SshProfiles)),
    item(SYSTEM, "action.check-for-updates", "Check for updates", "Look for a new version now", Control::Run { action: &Action::CheckForUpdates, label: "Check" }),
    item(SYSTEM, "action.report-problem", "Report a problem", "Open a prefilled issue with the version and system", Control::Run { action: &Action::ReportProblem, label: "Open form" }),
    item(SYSTEM, "action.open-repository", "GitHub", "Source code", Control::Run { action: &Action::OpenRepository, label: "Open" }),
    item(SYSTEM, "action.whats-new", "What's new", "Read the notes for this version", Control::Run { action: &Action::WhatsNew, label: "Read" }),
    item(SYSTEM, "appearance.language", "Interface language", "Menus, settings and hints; automatic follows the system", Control::Choice(LANGUAGES)),
    item(SYSTEM, "action.help-translate", "Contribute translations", "Translation files on GitHub", Control::Run { action: &Action::HelpTranslate, label: "Open" }),
    #[cfg(not(windows))]
    item(SYSTEM, "system.explorer-menu", "File manager context menu", "Adds \"Open in Aster\" for folders", Control::Toggle),
    #[cfg(windows)]
    item(SYSTEM, "system.explorer-menu", "Explorer context menu", "Aster commands for files and folders", Control::Toggle),
    item(SYSTEM, "updates.check-automatically", "Automatic updates", "Look for a new version at startup", Control::Toggle),
    item(SYSTEM, "action.open-log", "Application log", "Folder with the log files", Control::Run { action: &Action::OpenLog, label: "Open folder" }),
    item(SYSTEM, "action.diagnostics-report", "Diagnostics report", "System, config, shells and fonts, ready to review and attach to a bug report", Control::Run { action: &Action::DiagnosticsReport, label: "Open" }),
    item(SYSTEM, "action.import-terminal-settings", "Import terminal settings", "Import from a terminal configuration file", Control::Run { action: &Action::ImportTerminalSettings, label: "Import…" }),
    item(SYSTEM, "action.open-config-file", "Config file", "Opens in the system editor", Control::Run { action: &Action::OpenConfigFile, label: "Edit" }),
    item(SYSTEM, "system.autostart", "Autostart", "Launch Aster when you sign in", Control::Toggle),
    item(SYSTEM, "action.install-launcher", "Add to the applications menu", "Create a launcher for Aster and its profiles", Control::Run { action: &Action::ApplicationsMenu(true), label: "Add" }).only(Os::Linux),
    item(SYSTEM, "action.remove-launcher", "Remove from the applications menu", "Remove the launcher and its icon", Control::Run { action: &Action::ApplicationsMenu(false), label: "Remove" }).only(Os::Linux),
    item(SYSTEM, "system.url-scheme", "Aster links", "Allow aster:// links to open profiles and folders", Control::Toggle).details("Register Aster as the system handler for aster:// links. A link in a browser or document can open a folder or a profile, for example aster://profile?profileName=Work."),
    item(SYSTEM, "action.start-menu-shortcut", "Start menu shortcut", "Add Aster to the Start menu", Control::Run { action: &Action::StartMenuShortcut, label: "Create shortcut" }).only(Os::Windows),
    item(SYSTEM, "action.install-for-user", "Install for this user", "Copy Aster to your programs folder and register it for your account", Control::Run { action: &Action::InstallForUser, label: "Install" }).only(Os::Windows),
    item(SYSTEM, "action.set-default-terminal", "Default terminal", "Console applications open in another terminal", Control::Run { action: &Action::DefaultTerminal(true), label: "Use Aster" }).only(Os::Windows),
    item(SYSTEM, "action.restore-default-terminal", "Default terminal", "Console applications open in Aster tabs", Control::Run { action: &Action::DefaultTerminal(false), label: "Restore previous" }).only(Os::Windows),
    item(CONFIG_FILE, "info.config-path", "File path", "Location of the active configuration", Control::ReadOnly(Info::ConfigPath)),
    item(CONFIG_FILE, "action.edit-config", "Open in the editor", "Opens in the system editor", Control::Run { action: &Action::OpenConfigFile, label: "Edit" }),
    item(CONFIG_FILE, "action.open-config-folder", "Open the folder", "Folder with the config file", Control::Run { action: &Action::OpenConfigFolder, label: "Open folder" }),
    item(CONFIG_FILE, "info.config-status", "File status", "Check the configuration on disk", Control::ReadOnly(Info::ConfigStatus)),
    item(CONFIG_FILE, "action.show-default-config", "Show the defaults", "Open a copy of the default settings", Control::Run { action: &Action::ShowDefaultConfig, label: "Show" }),
];

pub fn get(config: &Config, key: &str) -> Option<Value> {
    ConfigValues::new(config).get(key).map(std::borrow::Cow::into_owned)
}

pub(crate) enum DisplayEntry {
    Raw(Value),
    Formatted(String),
}

pub(crate) type DisplayValues = std::collections::HashMap<&'static str, DisplayEntry>;

#[cfg(test)]
thread_local! { static LIST_FORMATS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

fn format_list(setting: &Setting, value: &Value) -> String {
    #[cfg(test)]
    LIST_FORMATS.set(LIST_FORMATS.get() + 1);
    if matches!(setting.control, Control::Table) || matches!(setting.key, "quick-select.patterns" | "terminal.font-ranges") {
        return value.to_string();
    }
    let Some(items) = value.as_array() else { return String::new() };
    if setting.key == "palette.hidden-commands" { return crate::setting_edit::display_ids(items); }
    items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
}

pub(crate) struct ConfigValues<'a> {
    pub(crate) display: Option<DisplayValues>,
    config: &'a Config,
    root: Option<Option<Value>>,
    sections: Vec<(&'static str, Option<Value>)>,
}

fn config_section(config: &Config, name: &str) -> Option<(&'static str, Option<Value>)> {
    fn value(section: &impl serde::Serialize) -> Option<Value> {
        Value::try_from(section).ok()
    }
    Some(match name {
        "clipboard" => ("clipboard", value(&config.clipboard)),
        "font" => ("font", value(&config.font)),
        "logging" => ("logging", value(&config.logging)),
        "mouse" => ("mouse", value(&config.mouse)),
        "privacy" => ("privacy", value(&config.privacy)),
        "window" => ("window", value(&config.window)),
        "power" => ("power", value(&config.power)),
        "key-tables" => ("key-tables", value(&config.key_tables)),
        "tab-rules-override-profile" => ("tab-rules-override-profile", value(&config.tab_rules_override_profile)),
        "accessibility" => ("accessibility", value(&config.accessibility)),
        "quick-select" => ("quick-select", value(&config.quick_select)),
        "palette" => ("palette", value(&config.palette)),
        "terminal" => ("terminal", value(&config.terminal)),
        "appearance" => ("appearance", value(&config.appearance)),
        "colors" => ("colors", value(&config.colors)),
        "panes" => ("panes", value(&config.panes)),
        "notifications" => ("notifications", value(&config.notifications)),
        "dock" => ("dock", value(&config.dock)),
        "vault" => ("vault", value(&config.vault)),
        "sync" => ("sync", value(&config.sync)),
        "ssh" => ("ssh", value(&config.ssh)),
        "system" => ("system", value(&config.system)),
        "updates" => ("updates", value(&config.updates)),
        "extensions" => ("extensions", value(&config.extensions)),
        "picker" => ("picker", value(&config.picker)),
        "builtin-profiles" => ("builtin-profiles", value(&config.builtin_profiles)),
        _ => return None,
    })
}

impl<'a> ConfigValues<'a> {
    pub(crate) fn new(config: &'a Config) -> Self {
        Self { config, root: None, sections: Vec::new(), display: None }
    }

    fn cached(&mut self, key: &'static str) -> Option<&mut DisplayEntry> {
        if !self.display.as_ref()?.contains_key(key) {
            let value = self.get(key)?.into_owned();
            self.display.as_mut()?.insert(key, DisplayEntry::Raw(value));
        }
        self.display.as_mut()?.get_mut(key)
    }

    pub(crate) fn displayed(&mut self, key: &'static str) -> Option<std::borrow::Cow<'_, Value>> {
        if self.display.is_none() || matches!(self.display.as_ref()?.get(key), Some(DisplayEntry::Formatted(_))) { return self.get(key); }
        match self.cached(key)? {
            DisplayEntry::Raw(value) => Some(std::borrow::Cow::Borrowed(value)),
            DisplayEntry::Formatted(_) => unreachable!(),
        }
    }

    pub(crate) fn list_text(&mut self, setting: &Setting) -> &str {
        let Some(entry) = self.cached(setting.key) else { return "" };
        if let DisplayEntry::Raw(value) = entry { *entry = DisplayEntry::Formatted(format_list(setting, value)); }
        let DisplayEntry::Formatted(text) = entry else { unreachable!() };
        text
    }

    pub(crate) fn get(&mut self, key: &str) -> Option<std::borrow::Cow<'_, Value>> {
        match key {
            "vault.encrypt-config" => return Some(std::borrow::Cow::Owned(Value::Boolean(self.config.vault.encrypt_config))),
            "vault.remember-minutes" => return Some(std::borrow::Cow::Owned(Value::Integer(self.config.vault.remember_minutes.into()))),
            _ => {}
        }
        if let Some(part) = crate::sync_settings::part(key) {
            return Some(std::borrow::Cow::Owned(Value::Boolean(self.config.sync.parts.contains(&part))));
        }
        let config = self.config;
        let (top, rest) = key.split_once('.').map_or((key, None), |(top, rest)| (top, Some(rest)));
        let at = match self.sections.iter().position(|(name, _)| *name == top) {
            Some(index) => self.sections[index].1.as_ref(),
            None => match config_section(config, top) {
                Some(section) => {
                    self.sections.push(section);
                    self.sections.last().and_then(|(_, value)| value.as_ref())
                }
                None => {
                    let root = self.root.get_or_insert_with(|| Value::try_from(config).ok()).as_ref()?;
                    return key.split('.').try_fold(root, |at, part| at.get(part)).map(std::borrow::Cow::Borrowed);
                }
            },
        }?;
        rest.map_or(Some(at), |rest| rest.split('.').try_fold(at, |at, part| at.get(part))).map(std::borrow::Cow::Borrowed)
    }
}

pub fn set(config: &Config, key: &str, value: Value) -> Result<Config, String> {
    if config.read_only() { return Err(config.read_only_message()); }
    if let Some(part) = crate::sync_settings::part(key) {
        let enabled = value.as_bool().ok_or_else(|| "expected a boolean".to_owned())?;
        let mut next = config.clone();
        next.sync.parts = crate::sync::Part::ALL.into_iter().filter(|p| if *p == part { enabled } else { config.sync.parts.contains(p) }).collect();
        return Ok(next);
    }
    if let Some(result) = crate::config_changes::section(config, key, &value) { return result; }
    let mut root = Value::try_from(config).map_err(|e| e.to_string())?;
    let mut at = &mut root;
    for part in key.split('.') {
        at = at.as_table_mut().ok_or_else(|| format!("{key} is not a table path"))?.entry(part).or_insert_with(|| Value::Table(Default::default()));
    }
    *at = value;
    let mut next: Config = root.try_into().map_err(|e: toml::de::Error| e.message().to_owned())?;
    next.layers.clone_from(&config.layers);
    next.included.clone_from(&config.included);
    next.version = config.version;
    Ok(next)
}

pub fn is_font_weight(key: &str) -> bool {
    matches!(key, "terminal.font-weight" | "terminal.font-weight-bold")
}

fn number_text(v: f64) -> String {
    let rounded = (v * 100.0).round() / 100.0;
    if rounded.fract() == 0.0 {
        format!("{}", rounded as i64)
    } else {
        format!("{rounded}")
    }
}

pub const SHORTCUTS: &str = "Keyboard shortcuts";
pub const EXTENSIONS: &str = "Extensions";
pub const PROFILES: &str = "Profiles";
pub const PAGE_IDS: [&str; PAGES.len()] = ["system", "appearance", "profiles", "terminal", "input", "colors", "dock", "shortcuts", "extensions", "search", "ssh", "window", "vault", "sync", "config-file"];
pub const PAGES: [&str; 15] = [SYSTEM, APPEARANCE, PROFILES, TERMINAL, INPUT, COLORS, DOCK, SHORTCUTS, EXTENSIONS, SEARCH, SSH, WINDOW, VAULT, SYNC, CONFIG_FILE];
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileRow {
    pub group: Option<String>,
    pub badge: String,
    pub tint: u32,
    pub id: String,
    pub name: String,
    pub detail: String,
    pub layout: bool,
    pub source: Option<crate::builtin_sources::BuiltinSource>,
    pub default: bool,
    pub hidden: bool,
}

impl ProfileRow {
    pub(crate) fn detail_text(&self) -> &str {
        if self.layout { t("Layout") } else { &self.detail }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SchemeRow {
    pub name: String,
    pub custom: bool,
    pub source: Option<String>,
    pub foreground: u32,
    pub background: u32,
    pub colors: [u32; 16],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultIssue {
    Locked, WrongPassphrase, Corrupted, Unsupported, SaveFailed, EmptyPassphrase, AlreadyConfigured, NotConfigured, Unavailable,
    EntryMissing, EmptyLabel, DuplicateLabel, ExportFailed, ImportFailed, ConfigReadFailed,
}

impl VaultIssue {
    pub fn message(self) -> &'static str {
        match self {
            Self::Locked => t("The vault is locked"),
            Self::WrongPassphrase => t("Wrong master passphrase"),
            Self::Corrupted => t("The vault is corrupted"),
            Self::Unsupported => t("Unsupported vault format"),
            Self::SaveFailed => t("Could not save the vault"),
            Self::EmptyPassphrase => t("Enter a master passphrase"),
            Self::AlreadyConfigured => t("The vault is already configured"),
            Self::NotConfigured => t("The vault is not configured"),
            Self::Unavailable => t("The vault is unavailable"),
            Self::EntryMissing => t("The secret no longer exists"),
            Self::EmptyLabel => t("Enter a label for the secret"),
            Self::DuplicateLabel => t("A key file already uses this label"),
            Self::ExportFailed => t("Could not create the export file"),
            Self::ImportFailed => t("Could not read the key file"),
            Self::ConfigReadFailed => t("Could not read the encrypted config"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultEntry {
    pub kind: aster_vault::SecretKind,
    pub key: String,
    pub label: String,
}

impl VaultEntry {
    pub(crate) fn kind_label(&self) -> &'static str {
        use aster_vault::SecretKind;
        match self.kind {
            SecretKind::SshPassword => t("SSH password"),
            SecretKind::KeyPassphrase => t("Key passphrase"),
            SecretKind::KeyFile => t("Key file"),
            SecretKind::Other => t("Other secret"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VaultView {
    pub configured: bool,
    pub unlocked: bool,
    pub entries: Vec<VaultEntry>,
    pub error: Option<VaultIssue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VaultRow {
    Create, Unlock, Manage, Import, Entry(usize),
}

impl VaultRow {
    fn text(self) -> (&'static str, &'static str) {
        match self {
            Self::Create => ("Set a master passphrase", "Encrypt new passwords in the config instead of using the system credential store"),
            Self::Unlock => ("Show vault contents", "The vault is locked"),
            Self::Manage => ("Manage vault", ""),
            Self::Import => ("Import key file", ""),
            Self::Entry(_) => ("", ""),
        }
    }

    pub(crate) fn labels(self, view: &VaultView) -> (&str, &str) {
        if let Self::Entry(i) = self {
            let entry = &view.entries[i];
            return (&entry.label, entry.kind_label());
        }
        let (label, hint) = self.text();
        (t(label), t(hint))
    }
}

impl VaultView {
    fn row(&self, index: usize) -> Option<VaultRow> {
        if !self.configured {
            return (index == 0).then_some(VaultRow::Create);
        }
        if !self.unlocked {
            return [VaultRow::Unlock, VaultRow::Manage].get(index).copied();
        }
        match index {
            0 => Some(VaultRow::Manage),
            1 => Some(VaultRow::Import),
            _ => self.entries.get(index - 2).map(|_| VaultRow::Entry(index - 2)),
        }
    }
}

pub(crate) use crate::setting_edit::InlineEdit;

pub fn split_args(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in text.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                    any = false;
                }
            }
            (None, c) => current.push(c),
        }
    }
    if any || !current.is_empty() {
        out.push(current);
    }
    out
}

pub fn join_args(args: &[String]) -> String {
    args.iter().map(|arg| {
        if !arg.is_empty() && !arg.contains(['"', '\'']) && !arg.contains(char::is_whitespace) {
            arg.clone()
        } else if arg.contains('"') && !arg.contains('\'') {
            format!("'{arg}'")
        } else {
            format!("\"{}\"", arg.replace('"', "\"'\"'\""))
        }
    }).collect::<Vec<_>>().join(" ")
}

pub(crate) fn profile_base(slug: &str, mut occupied: impl FnMut(&str) -> bool) -> String {
    let base = format!("custom:{slug}");
    if !occupied(&base) { return base; }
    (2..).map(|n| format!("{base}-{n}")).find(|id| !occupied(id)).unwrap_or(base)
}

pub(crate) fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_alphanumeric() {
            s.push(c);
        } else if !s.ends_with('-') {
            s.push('-');
        }
    }
    let s = s.trim_matches('-').to_owned();
    if s.is_empty() {
        "profile".into()
    } else {
        s
    }
}

fn shortcut_actions() -> &'static [Action] {
    static ACTIONS: std::sync::OnceLock<Vec<Action>> = std::sync::OnceLock::new();
    ACTIONS.get_or_init(|| Action::all().collect())
}

pub fn shortcut(item: usize) -> Option<Action> {
    shortcut_actions().get(item.checked_sub(SETTINGS.len())?).cloned()
}

pub(crate) fn shortcut_edit_key(key: Key, mods: Mods) -> bool {
    matches!(key, Key::Enter | Key::Insert) && mods == Mods::NONE || key == Key::Delete && !mods.ctrl && !mods.meta && !mods.alt
}

pub fn section_of(item: usize) -> &'static str {
    match shortcut(item) {
        Some(_) => SHORTCUTS,
        None => SETTINGS[item].section,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Measurements {
    pub font: String,
    pub size: (f32, f32),
    pub language: &'static str,
    pub atlas: u64,
    pub selected: usize,
    pub notice: Option<String>,
    pub capture: Option<Capture>,
    pub background_failed: bool,
    pub info: Vec<(usize, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsPage {
    pub(crate) measured: Option<Measurements>,
    row_layout: std::cell::RefCell<Option<RowLayout>>,
    os: Os,
    tray_supported: Option<bool>,
    pub query: String,
    pub shown: Vec<usize>,
    pub selected: usize,
    pub scroll: f32,
    pub(crate) font_matches: Vec<String>,
    pub(crate) font_index: usize,
    pub(crate) font_replace: bool,
    pub(crate) choice_menu: Option<ChoiceMenu>,
    pub(crate) editing: Option<InlineEdit>,
    pub(crate) capture: Option<Capture>,
    pub(crate) profile_actions: Vec<crate::picker::ProfileAction>,
    pub(crate) shortcut_rows: std::collections::BTreeMap<usize, ShortcutLayout>,
    pub(crate) info_rows: std::collections::BTreeMap<usize, Vec<String>>,
    pub(crate) hint_rows: std::collections::BTreeMap<usize, Vec<String>>,
    pub(crate) name_rows: std::collections::BTreeMap<usize, Vec<String>>,
    pub(crate) focus_visible: bool,
    pub notice: Option<String>,
    pub profiles: Vec<ProfileRow>,
    pub(crate) vault: VaultView,
    pub(crate) sync: crate::sync_settings::Page,
    launcher_installed: Option<bool>,
    default_terminal: crate::default_terminal::State,
    installation: crate::installation::State,
    pub(crate) vault_dialog: Option<VaultDialog>,
    vault_input_interrupted: bool,
    pub schemes: Vec<SchemeRow>,
    pub(crate) scheme_tab: SchemeTab,
    pub(crate) effective_scheme: String,
    pub(crate) deleting_scheme: Option<String>,
    pub(crate) scheme_editor: Option<crate::scheme_editor::SchemeEditor>,
    pub(crate) editor: Option<ProfileEditor>,
    pub(crate) group_editor: Option<GroupEditor>,
    pub(crate) defaults_kind: Option<crate::profile::ProfileKind>,
    pub(crate) groups: Vec<crate::profile::ProfileGroup>,
    pub(crate) collapsed: BTreeSet<Header>,
    tree: Vec<TreeRow>,
    pub deleting: Option<String>,
    pub page: usize,
    pub(crate) profiles_advanced: bool,
    pub(crate) show_hidden_profiles: bool,
    pub(crate) extensions: crate::extensions_page::Page,
    pub(crate) restart_pending: bool,
    pub(crate) row_shift: Option<RowShift>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowShift {
    pub offsets: std::collections::HashMap<String, f32>,
    pub since: std::time::Instant,
}

impl RowShift {
    pub(crate) fn offset(&self, key: &str, now: std::time::Instant) -> f32 {
        let left = 1.0 - crate::motion::eased(self.since, now, crate::motion::SLIDE);
        self.offsets.get(key).map_or(0.0, |offset| offset * left)
    }

    pub(crate) fn done(&self, now: std::time::Instant) -> bool {
        now.saturating_duration_since(self.since) >= crate::motion::SLIDE
    }
}

#[derive(Clone, Debug, PartialEq)]
struct NumberOptions {
    min: f64,
    max: f64,
    step: f64,
    steps: usize,
    integer: bool,
    percent: bool,
}

impl NumberOptions {
    fn number(&self, index: usize) -> f64 {
        ((self.min + index as f64 * self.step).min(self.max) * 1000.0).round() / 1000.0
    }
}

impl ChoiceMenu {
    fn len(&self) -> usize {
        self.numbers.as_ref().map_or(self.options.len(), |range| range.steps + 1)
    }

    pub(crate) fn label(&self, index: usize) -> std::borrow::Cow<'_, str> {
        let Some(range) = &self.numbers else { return self.options[index].1.as_str().into() };
        let n = range.number(index);
        if range.percent { format!("{:.0}%", n * 100.0).into() } else { number_text(n).into() }
    }

    fn value(self, index: usize) -> Option<Value> {
        if let Some(range) = self.numbers {
            if index > range.steps { return None; }
            let n = range.number(index);
            return Some(if range.integer { Value::Integer(n.round() as i64) } else { Value::Float(n) });
        }
        self.options.into_iter().nth(index).map(|o| o.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ChoiceMenu {
    pub options: Vec<(Value, String)>,
    numbers: Option<NumberOptions>,
    pub index: usize,
    first: usize,
}

impl SettingsPage {
    pub(crate) fn application_page(&self) -> bool {
        PAGES.get(self.page) == Some(&SYSTEM) && !self.searching()
    }

    pub(crate) fn colors_page(&self) -> bool {
        PAGES[self.page.min(PAGES.len() - 1)] == COLORS
    }

    pub fn new() -> Self {
        let mut page = Self::default();
        page.refilter();
        page
    }

    fn result_rank(&self, item: usize, query: &str) -> Option<(u8, usize)> {
        let rank = if let Some(setting) = SETTINGS.get(item) {
            match_rank(query, &[setting.label, t(setting.label)], &[setting.hint, t(setting.hint)], setting.key)
        } else if item < self.profile_base() {
            let rank = if let Some(entry) = self.profile_action(item) {
                shortcut_rank(&entry.action, entry.name.as_deref(), query)?
            } else {
                shortcut_rank(&shortcut_actions()[item - SETTINGS.len()], None, query)?
            };
            return Some((rank, PAGES.iter().position(|page| *page == SHORTCUTS).unwrap()));
        } else if let Some(profile) = self.profile_at(item) {
            match_rank(query, &[&profile.name], &[&profile.detail], &profile.id)
        } else if let Some(scheme) = self.scheme_at(item) {
            match_rank(query, &[&scheme.name], &[], "")
        } else if let Some(row) = self.vault_at(item) {
            let (label, hint) = row.labels(&self.vault);
            match_rank(query, &[label], &[hint], "")
        } else if let Some(row) = self.sync_row(item) {
            let (label, hint) = self.sync.labels(row);
            match_rank(query, &[&label], &[&hint], "")
        } else { 5 };
        Some((rank, PAGES.iter().position(|page| *page == self.section(item)).unwrap_or(PAGES.len())))
    }

    pub(crate) fn refilter(&mut self) {
        self.invalidate_measurements();
        self.choice_menu = None;
        let colors_page = self.colors_page();
        let folded = fold_query(&self.query);
        let query = if colors_page { "" } else { folded.as_str() };
        let page = PAGES[self.page.min(PAGES.len() - 1)];
        let global = self.searching() && !self.searching_vault();
        let include = |section: &str| global || page == section;
        self.tree = if include(PROFILES) {
            profiles_page::filtered_tree(&self.groups, &self.profiles, &self.collapsed, query, self.show_hidden_profiles)
        } else {
            Vec::new()
        };
        let base = self.profile_base();
        let mut shown: Vec<_> = (0..SETTINGS.len()).filter(|&i| {
            if !include(SETTINGS[i].section) || !SETTINGS[i].supported(self.os, self.tray_supported.unwrap_or(self.os == Os::Windows)) { return false; }
            let available = match SETTINGS[i].control {
                Control::Run { action: Action::ApplicationsMenu(install), .. } => self.launcher_installed == Some(!install),
                Control::Run { action: Action::InstallForUser, .. } => self.installation == crate::installation::State::Available,
                Control::Run { action: Action::DefaultTerminal(enable), .. } => self.default_terminal.offers(*enable),
                _ if SETTINGS[i].section == SYNC => self.sync.setting_visible(SETTINGS[i].key),
                _ => true,
            };
            available && (self.vault.configured || SETTINGS[i].key != "vault.encrypt-config") && (!colors_page || self.query.trim().is_empty() && !SchemeTab::matches_setting(SETTINGS[i].key)) && (query.is_empty() || item_matches(i, query))
        }).collect();
        let vault_rows = (0..).take_while(|_| include(VAULT)).map_while(|k| self.vault.row(k).map(|row| (k, row))).filter_map(|(k, row)| {
            if query.is_empty() { return Some(self.vault_base() + k); }
            let (source, hint) = row.text();
            let (label, detail) = row.labels(&self.vault);
            found(&format!("{VAULT} {} {source} {hint} {label} {detail}", t(VAULT)), query).then_some(self.vault_base() + k)
        });
        let before_vault = shown.iter().position(|&i| SETTINGS[i].section == VAULT).unwrap_or(shown.len());
        shown.splice(before_vault..before_vault, vault_rows);
        let sync_rows = (0..).take_while(|_| include(SYNC)).map_while(|i| self.sync.row(i).map(|row| (i, row))).filter_map(|(i, row)| {
            if query.is_empty() { return Some(self.sync_base() + i); }
            let (label, detail) = self.sync.labels(row);
            found(&format!("{SYNC} {} {label} {detail}", t(SYNC)), query).then_some(self.sync_base() + i)
        });
        let after_sync = shown.iter().rposition(|&i| SETTINGS.get(i).is_some_and(|s| s.section == SYNC)).map_or(shown.len(), |i| i + 1);
        shown.splice(after_sync..after_sync, sync_rows);
        let shortcuts = (SETTINGS.len()..base).take_while(|_| include(SHORTCUTS));
        let scheme_base = self.scheme_base();
        let schemes = self.schemes.iter().enumerate().take_while(|_| include(COLORS)).filter(|(_, row)| {
            folded.is_empty() || found(&row.name, &folded)
        }).map(|(k, _)| scheme_base + k);
        let after_colors = shown.iter().rposition(|&i| SETTINGS.get(i).is_some_and(|s| s.section == COLORS)).map_or(shown.len(), |n| n + 1);
        shown.splice(after_colors..after_colors, schemes);
        if colors_page && !self.query.is_empty() {
            if let Some(item) = self.scheme_item(&self.effective_scheme).filter(|i| !shown.contains(i)) {
                shown.push(item);
            }
        }
        shown.extend((base..base + self.tree.len()).chain(shortcuts));
        self.deleting = None;
        self.shown = if self.extensions_page() {
            Vec::new()
        } else if self.searching_vault() && !self.query.trim().is_empty() {
            shown.into_iter().filter(|i| matches!(self.vault_at(*i), Some(VaultRow::Entry(_)))).collect()
        } else if colors_page || self.query.trim().is_empty() {
            shown.into_iter().filter(|&i| {
                if self.profile_action(i).is_some() { return page == SHORTCUTS; }
                if self.section(i) != page { return false; }
                if page != PROFILES { return true; }
                if let Some(row) = self.tree_at(i) {
                    !matches!(row.kind, TreeKind::NewGroup) && (matches!(row.kind, TreeKind::DefaultsHeader | TreeKind::Defaults(_)) == self.profiles_advanced)
                } else {
                    (SETTINGS[i].key != "terminal.profile") == self.profiles_advanced
                }
            }).collect()
        } else {
            shown
        };
        if self.searching() {
            let mut ranked: Vec<_> = self.shown.iter().filter_map(|&item| self.result_rank(item, query).map(|rank| (rank, item))).collect();
            ranked.sort_by_key(|&(rank, _)| rank);
            self.shown.clear();
            self.shown.extend(ranked.into_iter().map(|(_, item)| item));
        }
        if self.application_page() {
            self.shown.sort_by_key(|&i| APPLICATION_ACTIONS.iter().position(|&key| SETTINGS[i].key == key).unwrap_or(APPLICATION_ACTIONS.len()));
        }
        self.deleting_scheme = None;
        if self.restore_edit() { return; }
        self.selected = 0;
        self.scroll = 0.0;
    }

    pub fn searching(&self) -> bool {
        !self.colors_page() && !self.extensions_page() && !self.query.trim().is_empty()
    }

    pub(crate) fn show_page(&mut self, page: usize) {
        self.page = page.min(PAGES.len() - 1);
        self.query.clear();
        self.font_matches.clear();
        self.font_replace = false;
        self.capture = None;
        self.editing = None;
        self.cancel_vault_input();
        self.notice = None;
        self.refilter();
    }

    pub fn current(&self) -> Option<&'static Setting> {
        self.shown.get(self.selected).and_then(|&i| SETTINGS.get(i))
    }

    pub fn current_shortcut(&self) -> Option<Action> {
        self.shown.get(self.selected).and_then(|&i| self.shortcut(i))
    }

    fn profile_action(&self, item: usize) -> Option<&crate::picker::ProfileAction> {
        self.profile_actions.get(item.checked_sub(SETTINGS.len() + shortcut_actions().len())?)
    }

    pub(crate) fn shortcut(&self, item: usize) -> Option<Action> {
        shortcut(item).or_else(|| self.profile_action(item).map(|entry| entry.action.clone()))
    }

    pub(crate) fn shortcut_name(&self, item: usize) -> Option<&str> {
        self.profile_action(item)?.name.as_deref()
    }

    fn profile_base(&self) -> usize {
        SETTINGS.len() + shortcut_actions().len() + self.profile_actions.len()
    }

    pub fn profile_at(&self, item: usize) -> Option<&ProfileRow> {
        match self.tree_at(item)?.kind {
            TreeKind::Profile(k) => self.profiles.get(k),
            _ => None,
        }
    }

    pub(crate) fn tree_at(&self, item: usize) -> Option<&TreeRow> {
        self.tree.get(item.checked_sub(self.profile_base())?)
    }

    pub(crate) fn row_key(&self, item: usize) -> String {
        match self.tree_at(item).map(|row| &row.kind) {
            Some(TreeKind::Profile(k)) => format!("profile {}", self.profiles[*k].id),
            Some(kind) => format!("tree {kind:?}"),
            None if item >= self.scheme_base() => format!("after {}", item - self.scheme_base()),
            None => format!("item {item}"),
        }
    }

    pub fn is_new_profile(&self, item: usize) -> bool {
        self.tree_at(item).is_some_and(|r| r.kind == TreeKind::NewProfile)
    }

    fn scheme_base(&self) -> usize {
        self.profile_base() + self.tree.len()
    }

    pub fn scheme_at(&self, item: usize) -> Option<&SchemeRow> {
        item.checked_sub(self.scheme_base()).and_then(|k| self.schemes.get(k))
    }

    pub(crate) fn scheme_item(&self, name: &str) -> Option<usize> {
        self.schemes.iter().position(|s| s.name.eq_ignore_ascii_case(name)).map(|k| self.scheme_base() + k)
    }

    fn vault_base(&self) -> usize {
        self.scheme_base() + self.schemes.len()
    }

    pub(crate) fn vault_at(&self, item: usize) -> Option<VaultRow> {
        self.vault.row(item.checked_sub(self.vault_base())?)
    }

    fn sync_base(&self) -> usize {
        self.vault_base() + self.vault.entries.len() + 2
    }

    pub(crate) fn sync_row(&self, item: usize) -> Option<crate::sync_settings::Row> {
        self.sync.row(item.checked_sub(self.sync_base())?)
    }

    pub(crate) fn editing(&self) -> bool {
        self.editing.is_some() || self.editing_passphrase()
    }

    pub(crate) fn editing_passphrase(&self) -> bool {
        self.vault_dialog.is_some() || self.vault_input_interrupted
    }

    pub(crate) fn edit_text(&self) -> &str {
        self.editing.as_ref().map(InlineEdit::text).unwrap_or_default()
    }

    pub(crate) fn cancel_vault_input(&mut self) {
        self.vault_dialog = None;
        self.vault_input_interrupted = false;
    }

    pub(crate) fn searching_vault(&self) -> bool {
        PAGES[self.page] == VAULT && self.vault.unlocked
    }

    pub(crate) fn vault_notice(&self) -> Option<&str> {
        if self.vault_input_interrupted {
            return Some(t("Vault state changed. Press Esc to leave this field."));
        }
        self.notice.as_deref().or_else(|| self.vault.error.map(VaultIssue::message))
    }

    pub fn section(&self, item: usize) -> &'static str {
        if self.sync_row(item).is_some() {
            SYNC
        } else if self.vault_at(item).is_some() {
            VAULT
        } else if self.scheme_at(item).is_some() {
            COLORS
        } else if let Some(entry) = self.profile_action(item) {
            if crate::settings_search::profile_shortcut(&entry.action) { PROFILES } else { SHORTCUTS }
        } else if self.tree_at(item).is_some() {
            PROFILES
        } else {
            section_of(item)
        }
    }

    pub fn current_item(&self) -> Option<usize> {
        self.shown.get(self.selected).copied()
    }

    fn step(&mut self, delta: isize) {
        if self.shown.is_empty() && !self.restart_pending {
            return;
        }
        let last = self.shown.len() as isize - 1 + isize::from(self.restart_pending);
        self.selected = (self.selected as isize + delta).clamp(0, last) as usize;
        if self.current_item().and_then(|i| self.tree_at(i)).is_some_and(|r| r.kind == TreeKind::DefaultsHeader) {
            self.selected = (self.selected as isize + delta.signum()).clamp(0, last) as usize;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RowKind {
    Section(&'static str),
    Item(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub kind: RowKind,
    pub rect: Rect,
    pub control: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SettingsGeometry {
    pub page: Rect,
    pub title: Rect,
    pub page_menu: Option<Rect>,
    pub field: Rect,
    pub clear: Rect,
    pub list: Rect,
    pub rows: Vec<Row>,
    pub pages: Vec<Rect>,
    pub suggestions: Vec<(usize, Rect)>,
    pub restart: Option<Rect>,
    pub profile_tabs: Option<[Rect; 2]>,
    pub show_hidden: Option<Rect>,
    pub height: f32,
    pub(crate) scroll: f32,
    pub(crate) scheme_bar: Option<SchemeBar>,
    pub(crate) font_sample: Option<Rect>,
    pub(crate) about: Option<Rect>,
}

#[derive(Clone, Copy)]
pub(crate) struct Scrollbar {
    pub track: Rect,
    width: f32,
    height: f32,
    maximum: f32,
}

impl Scrollbar {
    pub(crate) fn new(track: Rect, width: f32, minimum_height: f32, maximum: f32) -> Option<Self> {
        Self::for_viewport(track, width, minimum_height, track.h, maximum)
    }

    pub(crate) fn for_viewport(track: Rect, width: f32, minimum_height: f32, viewport: f32, maximum: f32) -> Option<Self> {
        (maximum > 0.0 && track.h > 1.0).then(|| {
            let height = (track.h * viewport / (viewport + maximum)).round().max(minimum_height).min(track.h - 1.0);
            Self { track, width, height, maximum }
        })
    }

    pub(crate) fn thumb(self, scroll: f32) -> Rect {
        let x = self.track.x + (self.track.w - self.width) / 2.0;
        Rect::new(x, self.thumb_top(scroll).round(), self.width, self.height)
    }

    pub(crate) fn thumb_top(self, scroll: f32) -> f32 {
        self.track.y + (self.track.h - self.height) * (scroll / self.maximum).clamp(0.0, 1.0)
    }

    pub(crate) fn scroll_at(self, y: f32, grab: f32) -> f32 {
        ((y - self.track.y - grab) / (self.track.h - self.height)).clamp(0.0, 1.0) * self.maximum
    }
}

impl SettingsGeometry {
    pub(crate) fn scrollbar(&self, scale: f32) -> Option<Scrollbar> {
        let list = self.list;
        let track = Rect::new(list.right() + (4.0 * scale).round(), list.y, (12.0 * scale).round(), list.h);
        Scrollbar::new(track, (4.0 * scale).round(), (24.0 * scale).round(), self.height - list.h)
    }
}

pub fn control_width(control: Control) -> f32 {
    match control {
        Control::Toggle => TOGGLE_WIDTH,
        Control::ReadOnly(_) => 0.0,
        _ => CONTROL_WIDTH,
    }
}

pub(crate) fn column_widths(content: Rect, s: f32) -> (f32, f32, f32) {
    let total = (1080.0 * s).min(content.w - 32.0 * s).max(240.0 * s).round();
    let side_w = if total >= 640.0 * s { (200.0 * s).round() } else { 0.0 };
    let gap = if side_w > 0.0 { (24.0 * s).round() } else { 0.0 };
    (total, side_w, total - side_w - gap)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShortcutLayout {
    pub label_width: f32,
    pub chips: Vec<(Vec<String>, Rect)>,
    pub hint_top: f32,
    pub id_width: f32,
    pub hint_lines: Vec<String>,
    pub height: f32,
}

impl ShortcutLayout {
    pub fn new(width: f32, s: f32, bindings: Vec<String>, hint: &str, mut measure: impl FnMut(&str) -> f32) -> Self {
        let pad = (14.0 * s).round();
        let inner = (width - 2.0 * pad).max(1.0);
        let wrap = |text: &str, limit: f32, measure: &mut dyn FnMut(&str) -> f32| {
            let mut lines = Vec::new();
            let mut current = String::new();
            for word in text.split_whitespace() {
                if !current.is_empty() {
                    let next = format!("{current} {word}");
                    if measure(&next) <= limit {
                        current = next;
                        continue;
                    }
                    lines.push(std::mem::take(&mut current));
                }
                current.push_str(word);
            }
            if !current.is_empty() {
                lines.push(current);
            }
            lines
        };
        let mut x = pad;
        let mut y = 0.0;
        let mut bottom = y;
        let mut chips = Vec::new();
        for text in bindings {
            let lines = if measure(&text) + 34.0 * s > inner { wrap(&text, inner - 34.0 * s, &mut measure) } else { vec![text] };
            let w = (lines.iter().map(|l| measure(l)).fold(0.0, f32::max) + 34.0 * s).ceil().min(inner);
            if x + w > width - pad && x > pad {
                x = pad;
                y = bottom + 5.0 * s;
            }
            let r = Rect::new(x, y, w, (6.0 + lines.len() as f32 * 16.0) * s);
            chips.push((lines, r));
            bottom = bottom.max(r.bottom());
            x = r.right() + 5.0 * s;
        }
        let mut label_width = inner;
        for group in chips.chunk_by_mut(|a, b| a.1.y == b.1.y) {
            let dx = width - pad - group.last().unwrap().1.right();
            label_width = label_width.min(dx - 12.0 * s);
            let h = group.iter().map(|(_, r)| r.h).fold(0.0, f32::max);
            for (_, r) in group {
                r.x += dx;
                r.y += ((h - r.h) * 0.5).round();
            }
        }
        let stacked = inner < 420.0 * s || label_width < 220.0 * s;
        if stacked { label_width = inner; }
        let hint_lines = wrap(hint, label_width, &mut measure);
        let hint_height = 16.0 * s * hint_lines.len() as f32;
        let height = if stacked {
            32.0 * s + bottom + 6.0 * s + hint_height + 10.0 * s
        } else {
            (22.0 * s + hint_height).max(bottom) + 24.0 * s
        }.ceil();
        let offset = if stacked { 32.0 * s } else { ((height - bottom) * 0.5).round() };
        for (_, chip) in &mut chips { chip.y += offset; }
        let hint_top = if stacked { offset + bottom + 6.0 * s } else { 34.0 * s };
        Self { label_width, chips, hint_top, id_width: 0.0, hint_lines, height }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct RowLayout {
    item_rows: Vec<usize>,
    list: Rect,
    scale: f32,
    rows: Vec<Row>,
    height: f32,
    about: Option<Rect>,
}

impl SettingsPage {
    pub(crate) fn invalidate_measurements(&mut self) {
        self.measured = None;
        self.row_layout.get_mut().take();
    }

    pub(crate) fn shortcut_changes(&self, next: &Measurements) -> Option<usize> {
        let old = self.measured.as_ref()?;
        if old.size != next.size || old.atlas != next.atlas || old.font != next.font || old.language != next.language ||
            old.background_failed != next.background_failed || old.info != next.info { return None; }
        for state in [old, next] {
            let action = self.shortcut(*self.shown.get(state.selected)?)?;
            if state.capture.as_ref().is_some_and(|c| c.action != action) { return None; }
        }
        Some(old.selected)
    }

    pub(crate) fn replace_shortcut(&mut self, n: usize, layout: ShortcutLayout) {
        let height = layout.height;
        self.shortcut_rows.insert(self.shown[n], layout);
        let Some(cache) = self.row_layout.get_mut() else { return };
        let Some(&i) = cache.item_rows.get(n) else { return };
        let row = &mut cache.rows[i];
        let delta = height - row.rect.h;
        if delta == 0.0 { return; }
        row.rect.h = height;
        row.control.y = row.rect.y + ((height - row.control.h) / 2.0).round();
        cache.height += delta;
        for row in &mut cache.rows[i + 1..] {
            row.rect.y += delta;
            if matches!(row.kind, RowKind::Item(_)) { row.control.y += delta; }
        }
    }

    pub(crate) fn update_measurements(&mut self, measured: Measurements) {
        self.measured = Some(measured);
        self.row_layout.get_mut().take();
    }
}

impl SettingsGeometry {
    pub(crate) fn present_rows(&mut self, page: &SettingsPage, scroll: f32, now: std::time::Instant, animate: bool) -> bool {
        let offset = self.scroll.round() - scroll.round();
        let shift = page.row_shift.as_ref().filter(|shift| animate && now >= shift.since && !shift.done(now));
        if offset == 0.0 && shift.is_none() { return false; }
        for row in &mut self.rows {
            let slide = match (shift, row.kind) {
                (Some(shift), RowKind::Item(n)) => page.shown.get(n).map_or(0.0, |&item| shift.offset(&page.row_key(item), now)),
                _ => 0.0,
            };
            row.rect.y += offset + slide;
            row.control.y += offset + slide;
        }
        if let Some(about) = &mut self.about { about.y += offset; }
        shift.is_some()
    }
}

pub fn geometry(content: Rect, s: f32, page: &SettingsPage) -> SettingsGeometry {
    page_geometry(content, s, page, None)
}

fn page_geometry(content: Rect, s: f32, page: &SettingsPage, viewport: Option<f32>) -> SettingsGeometry {
    let (total, side_w, width) = column_widths(content, s);
    let x0 = (content.x + (content.w - total) / 2.0).round();
    let x = x0 + total - width;
    let top = content.y + (18.0 * s).round();
    let header_h = (40.0 * s).round();
    let field_w = (300.0 * s).min(width * 0.5).round();
    let field = Rect::new(x0 + total - field_w, top, field_w, header_h);
    let clear = Rect::new(field.right() - header_h, top, header_h, header_h).inset(5.0 * s, 5.0 * s);
    let show_filter = PAGES.get(page.page) == Some(&PROFILES) && !page.profiles_advanced;
    let title_end = field.x;
    let title = Rect::new(x0, top, (title_end - x0 - 8.0 * s).max(0.0), header_h);
    let page_menu = (side_w == 0.0 && title.w > 0.0).then_some(title);
    let list_top = field.bottom() + (14.0 * s).round();
    let bottom = content.bottom() - 12.0 * s;
    let restart = (page.restart_pending && bottom >= list_top + 38.0 * s).then(|| {
        let w = (242.0 * s).min(width);
        Rect::new(x + width - w, bottom - 34.0 * s, w, 34.0 * s)
    });
    let profile_tabs = (!page.searching() && PAGES.get(page.page) == Some(&PROFILES)).then(|| {
        let w = (142.0 * s).min((width - 6.0 * s) * 0.5);
        [Rect::new(x, list_top, w, 30.0 * s), Rect::new(x + w + 6.0 * s, list_top, w, 30.0 * s)]
    });
    let scheme_bar = page.colors_page().then(|| SchemeBar::new(Rect::new(x, list_top, width, 0.0), s));
    let list_bottom = restart.map_or(bottom, |r| r.y - 8.0 * s);
    let sample_top = scheme_bar.map_or(list_top, |bar| bar.current.bottom() + (6.0 * s).round());
    let sample_height = (84.0 * s).min((list_bottom - sample_top).max(0.0) * 0.35).round();
    let font_sample = (!page.searching() && matches!(PAGES[page.page.min(PAGES.len() - 1)], APPEARANCE | COLORS) && sample_height > 0.0)
        .then(|| Rect::new(x, sample_top, width, sample_height));
    let rows_top = font_sample.map_or_else(|| profile_tabs.map_or(sample_top, |tabs| tabs[0].bottom() + 4.0 * s), |sample| sample.bottom() + (6.0 * s).round());
    let show_hidden = show_filter.then(|| Rect::new(x, rows_top + 2.0 * s, (200.0 * s).min(width), 32.0 * s));
    let rows_top = show_hidden.map_or(rows_top, |r| r.bottom() + 4.0 * s);
    let list = Rect::new(x, rows_top, width, (list_bottom - rows_top).max(0.0));
    let page_h = (34.0 * s).min((bottom - list_top).max(0.0) / PAGES.len() as f32).floor().max(1.0);
    let pages = if side_w > 0.0 { (0..PAGES.len()).map(|k| Rect::new(x0, list_top + k as f32 * page_h, side_w, page_h - (2.0 * s).round())).collect() } else { Vec::new() };
    let mut slot = page.row_layout.borrow_mut();
    if page.measured.is_none() || slot.as_ref().is_some_and(|layout| layout.list != list || layout.scale != s) { *slot = None; }
    let layout = slot.get_or_insert_with(|| build_rows(page, list, s));
    let height = layout.height;
    let scroll = page.scroll.clamp(0.0, (height - list.h).max(0.0));
    let snapped = scroll.round();
    let mut about = layout.about;
    let mut rows = if let Some(visible) = viewport.filter(|_| about.is_none()) {
        let visible = visible.clamp(0.0, (height - list.h).max(0.0)).round();
        let start = layout.rows.partition_point(|r| r.rect.bottom() < list.y + visible);
        let end = layout.rows.partition_point(|r| r.rect.y <= list.bottom() + visible);
        layout.rows[start..end.max(start)].to_vec()
    } else {
        layout.rows.clone()
    };
    drop(slot);
    if let Some(rect) = &mut about { rect.y -= snapped; }
    for row in &mut rows {
        row.rect.y -= snapped;
        if matches!(row.kind, RowKind::Item(_)) { row.control.y -= snapped; }
    }
    let suggestions = suggestions(page, &rows, list, s);
    SettingsGeometry { page: content, title, page_menu, field, clear, list, rows, pages, suggestions, height, scroll, scheme_bar, font_sample, about, restart, profile_tabs, show_hidden }
}

fn build_rows(page: &SettingsPage, list: Rect, s: f32) -> RowLayout {
    let (x, width) = (list.x, list.w);
    let section_h = (52.0 * s).round();
    let first_section_h = (32.0 * s).round();
    let control_h = (CONTROL_HEIGHT * s).round();
    let mut rows = Vec::new();
    let mut y = list.y;
    let mut section = "";
    let mut about = None;
    let mut first = 0;
    if page.application_page() {
        let gap = (8.0 * s).round();
        let card_h = (56.0 * s).round();
        let about_h = (184.0 * s).round();
        let side_by_side = width >= (530.0 * s).round();
        let about_w = if side_by_side { ((width - gap) * 0.43).round() } else { width };
        let brand = Rect::new(x, y, about_w, about_h);
        about = Some(brand);
        let button_w = (224.0 * s).round().min(about_w - 20.0 * s);
        let button = Rect::new(x + ((about_w - button_w) / 2.0).round(), brand.bottom() - (48.0 * s).round(), button_w, (32.0 * s).round());
        rows.push(Row { kind: RowKind::Item(0), rect: button, control: button });
        let (cards_x, cards_w) = if side_by_side { (brand.right() + gap, width - about_w - gap) } else { (x, width) };
        let mut card_y = if side_by_side { y } else { brand.bottom() + gap };
        for n in 1..APPLICATION_ACTIONS.len() {
            let card = Rect::new(cards_x, card_y, cards_w, card_h);
            rows.push(Row { kind: RowKind::Item(n), rect: card, control: card });
            card_y += card_h + gap;
        }
        first = APPLICATION_ACTIONS.len();
        y = brand.bottom().max(card_y);
    }
    for (n, &i) in page.shown.iter().enumerate().skip(first) {
        #[cfg(test)]
        record_list_work(1, 0);
        let row_section = if about.is_some() {
            APPLICATION_SETTINGS
        } else if SETTINGS.get(i).is_some_and(|s| s.key == "appearance.software-rendering") {
            "Workarounds"
        } else if SETTINGS.get(i).is_some_and(|s| matches!(s.key,"terminal.images" | "terminal.image-file-transfer" | "terminal.images-memory-mb")) {
            "Rendering"
        } else {
            page.section(i)
        };
        if row_section != section {
            section = row_section;
            if section != PROFILES || page.searching() || PAGES.get(page.page) != Some(&PROFILES) {
                let h = if y == list.y { first_section_h } else { section_h };
                rows.push(Row { kind: RowKind::Section(section), rect: Rect::new(x, y, width, h), control: Rect::default() });
                y += h;
            }
        }
        let sync_row = page.sync_row(i);
        let item_h = match page.tree_at(i).map(|r| &r.kind) {
            Some(TreeKind::Profile(_)) => (50.0 * s).round(),
            Some(_) => (38.0 * s).round(),
            None if sync_row.is_some_and(|row| row.stacked(width, s)) => (86.0 * s).round(),
            None => match page.shortcut_rows.get(&i) {
                Some(layout) => layout.height,
                None => card_height(page.name_rows.get(&i).map_or(1, |lines| lines.len().max(1)), page.info_rows.get(&i).or_else(|| page.hint_rows.get(&i)).map_or(1, |lines| lines.len().max(1)), s),
            },
        };
        let rect = Rect::new(x, y, width, item_h);
        let (cw, ch) = match SETTINGS.get(i).map(|s| s.control) {
            Some(Control::Toggle) => (control_size(Control::Toggle, width, s), (20.0 * s).round()),
            Some(c) => (control_size(c, width, s), control_h),
            None if page.scheme_at(i).is_some() => ((300.0 * s).min(width * 0.45).round(), (36.0 * s).round()),
            None => ((CONTROL_WIDTH * s).min(width * 0.45).round(), control_h),
        };
        let control = sync_row.map_or_else(|| Rect::new(rect.right() - cw - (CARD_PAD * s).round(), rect.y + ((item_h - ch) / 2.0).round(), cw, ch), |row| row.control(rect, s));
        rows.push(Row { kind: RowKind::Item(n), rect, control });
        y += item_h;
    }
    let item_rows = rows.iter().enumerate().filter_map(|(i, r)| matches!(r.kind, RowKind::Item(_)).then_some(i)).collect();
    RowLayout { item_rows, list, scale: s, height: y - list.y, rows, about }
}

fn suggestions(page: &SettingsPage, rows: &[Row], list: Rect, s: f32) -> Vec<(usize, Rect)> {
    let (count, index, first) = page.choice_menu.as_ref().map_or((page.font_matches.len(), page.font_index, 0), |menu| (menu.len(), menu.index, menu.first));
    let mut suggestions = Vec::new();
    if count > 0 {
        if let Some(row) = rows.iter().find(|r| r.kind == RowKind::Item(page.selected)) {
            let anchor = row.control;
            if anchor.y >= list.y && anchor.bottom() <= list.bottom() {
                let h = (26.0 * s).round();
                let below = ((list.bottom() - anchor.bottom()) / h) as usize;
                let above = ((anchor.y - list.y) / h) as usize;
                let wanted = count.min(8);
                let flip = below < wanted && above > below;
                let visible = wanted.min(if flip { above } else { below });
                let first = first.min(index).min(count - visible).max((index + 1).saturating_sub(visible));
                let top = if flip { anchor.y - visible as f32 * h } else { anchor.bottom() };
                suggestions.extend((0..visible).map(|i| (first + i, Rect::new(anchor.x, top + i as f32 * h, anchor.w, h))));
            }
        }
    }
    suggestions
}

impl App {
    pub fn vault_state(&mut self, view: VaultView) {
        if self.vault == view {
            return;
        }
        self.refresh_prompt_secrets(&view);
        for page in self.settings.iter_mut().chain(&mut self.settings_stash) {
            let current = page.current_item();
            let old_row = current.and_then(|item| page.vault_at(item));
            let old_entry = match old_row {
                Some(VaultRow::Entry(i)) => Some(page.vault.entries[i].clone()),
                _ => None,
            };
            let scroll = page.scroll;
            if page.vault.unlocked && !view.unlocked {
                let interrupted = page.vault_dialog.as_ref().is_some_and(|dialog| dialog.kind.sensitive() && !dialog.waiting);
                page.cancel_vault_input();
                page.vault_input_interrupted = interrupted;
                if PAGES[page.page] == VAULT {
                    page.query.clear();
                }
            }
            if old_row.is_some() {
                page.notice = None;
            }
            page.vault = view.clone();
            page.refilter();
            let at = page.shown.iter().position(|&item| match old_row {
                Some(VaultRow::Entry(_)) => matches!(page.vault_at(item), Some(VaultRow::Entry(k)) if old_entry.as_ref().is_some_and(|old| page.vault.entries[k].key == old.key && page.vault.entries[k].kind == old.kind)),
                Some(row) => page.vault_at(item) == Some(row),
                None => Some(item) == current,
            });
            if let Some(n) = at {
                page.selected = n;
                page.scroll = scroll;
            }
        }
        self.vault = view;
        if self.overlay.as_ref().is_some_and(|o| matches!(o.kind, crate::overlay::OverlayKind::TypeSecret(_))) {
            if self.vault.unlocked {
                let picks = self.secret_picks();
                if let Some(overlay) = &mut self.overlay { overlay.replace_results(picks); }
            } else {
                self.overlay = None;
                self.type_secret_request = None;
            }
        }
        self.reveal_selected();
        self.dirty = true;
    }

    #[cfg(test)]
    pub(crate) fn settings_open(&self) -> bool {
        self.settings.is_some()
    }

    pub(crate) fn open_profile_settings(&mut self) {
        self.show_profile_settings(None);
    }

    pub(crate) fn select_profile_settings(&mut self, id: &str) {
        self.show_profile_settings(Some(id));
    }

    fn show_profile_settings(&mut self, select: Option<&str>) {
        self.open_settings();
        if !self.finish_inline_edit() { return; }
        let profiles = self.profile_rows();
        if let Some(page) = self.settings.as_mut() {
            page.profiles = profiles;
            if let Some(id) = select {
                if page.profiles.iter().any(|p| p.id == id && p.hidden && !p.default) { page.show_hidden_profiles = true; }
                profiles_page::reveal_profile(id, &page.groups, &page.profiles, &mut page.collapsed);
                self.profile_collapsed.clone_from(&page.collapsed);
            }
            page.editor = None;
            page.group_editor = None;
            page.defaults_kind = None;
            page.capture = None;
            page.deleting = None;
            page.profiles_advanced = false;
            page.show_page(PAGES.iter().position(|p| *p == PROFILES).unwrap_or(0));
            if let Some(at) = page.shown.iter().position(|&i| match select {
                Some(id) => page.profile_at(i).is_some_and(|p| p.id == id),
                None => page.profile_at(i).is_some() || page.is_new_profile(i),
            }) {
                page.selected = at;
            }
        }
        self.reveal_selected();
        self.dirty = true;
    }

    pub(crate) fn fresh_settings_page(&self) -> SettingsPage {
        let mut page = SettingsPage { profiles: self.profile_rows(), profile_actions: self.dynamic_actions(), groups: self.config.groups.clone(), collapsed: self.profile_collapsed.clone(), schemes: self.scheme_rows(), vault: self.vault.clone(), launcher_installed: self.launcher_installed, default_terminal: self.default_terminal, installation: self.installation, restart_pending: self.restart_pending(), ..SettingsPage::default() };
        page.tray_supported = Some(self.tray_supported);
        page.sync = crate::sync_settings::Page { backend: self.config.sync.backend, ready: self.config.sync.ready(), entries: self.sync_view.entries.clone(), ..Default::default() };
        page.refilter();
        page
    }

    pub(crate) fn show_settings_page(&mut self, k: usize) {
        if !self.finish_inline_edit() { return; }
        let tab = self.active_scheme_tab();
        self.config_editor.focus = None;
        self.config_editor.cancel_paste();
        let Some(page) = self.settings.as_mut() else { return };
        self.list_motion.settings = Default::default();
        page.show_page(k);
        page.sync.delete = None;
        if page.colors_page() {
            self.select_scheme_tab(tab);
        }
        self.visit_extensions_page();
        self.reveal_selected();
        self.refresh_sync_page();
    }

    fn toggle_hidden_profile_filter(&mut self) {
        self.commit_edit();
        if let Some(page) = &mut self.settings {
            page.show_hidden_profiles = !page.show_hidden_profiles;
            page.refilter();
        }
        self.list_motion.settings = Default::default();
        self.dirty = true;
    }

    fn show_profiles_tab(&mut self, advanced: bool) {
        self.commit_edit();
        self.list_motion.settings = Default::default();
        if let Some(page) = self.settings.as_mut() {
            page.profiles_advanced = advanced;
            page.refilter();
        }
        self.dirty = true;
    }

    pub(crate) fn restore_settings_page(&mut self) {
        self.config_editor.load_deferred();
        self.list_motion.settings = Default::default();
        self.settings = Some(self.settings_stash.take().unwrap_or_else(|| self.fresh_settings_page()));
        self.effects.push(Effect::CheckConfigFile);
        self.refresh_sync_page();
    }

    pub fn set_config_path(&mut self, path: Option<String>) {
        self.config_path = path;
        self.dirty = true;
    }

    pub fn set_start_menu_shortcut(&mut self, exists: bool) {
        if self.start_menu_shortcut != exists {
            self.start_menu_shortcut = exists;
            self.dirty = true;
        }
    }

    pub fn set_installation(&mut self, state: crate::installation::State) {
        self.installation = state;
    }

    pub fn installation_error(&mut self, error: &str) {
        self.settings_notice(crate::installation::failed(true, error));
    }

    pub fn start_menu_shortcut_error(&mut self, error: &str) {
        self.settings_notice(tf("Could not update the shortcut: {error}", &[("error", error)]));
    }

    pub fn set_config_encrypted(&mut self, encrypted: bool) {
        self.config_encrypted = encrypted;
        self.dirty = true;
    }

    pub fn set_config_status(&mut self, error: Option<String>) {
        self.config_status = Some(error.map_or(Ok(()), Err));
        self.dirty = true;
    }

    pub fn set_tray_supported(&mut self, supported: bool) {
        self.tray_supported = supported;
        for page in self.settings.iter_mut().chain(self.settings_stash.iter_mut()) {
            page.tray_supported = Some(supported);
            page.refilter();
        }
    }

    pub fn set_launcher_installed(&mut self, installed: bool) {
        if self.launcher_installed == Some(installed) {
            return;
        }
        self.launcher_installed = Some(installed);
        for page in self.settings.iter_mut().chain(self.settings_stash.iter_mut()) {
            let (selected, scroll) = (page.selected, page.scroll);
            page.launcher_installed = self.launcher_installed;
            page.refilter();
            if page.editing.is_none() { page.selected = selected.min(page.shown.len().saturating_sub(1)); }
            page.scroll = scroll;
        }
        self.reveal_selected();
        self.dirty = true;
    }

    pub fn launcher_error(&mut self, error: &str) {
        self.settings_notice(tf("Could not update the applications menu: {error}", &[("error", error)]));
    }

    pub fn set_default_terminal_state(&mut self, state: crate::default_terminal::State) {
        if self.default_terminal == state {
            return;
        }
        self.default_terminal = state;
        for page in self.settings.iter_mut().chain(self.settings_stash.iter_mut()) {
            let (selected, scroll) = (page.selected, page.scroll);
            page.default_terminal = state;
            page.refilter();
            if page.editing.is_none() { page.selected = selected.min(page.shown.len().saturating_sub(1)); }
            page.scroll = scroll;
        }
        self.reveal_selected();
        self.dirty = true;
    }

    pub fn default_terminal_error(&mut self, error: &str) {
        self.settings_notice(tf("Could not change the default terminal: {error}", &[("error", error)]));
    }

    fn settings_notice(&mut self, message: String) {
        if let Some(page) = self.settings.as_mut() {
            page.notice = Some(message);
        } else {
            self.toast(message, crate::app::TOAST);
        }
        self.dirty = true;
    }

    pub fn global_hotkey_refused(&mut self, key: &str) {
        if key != self.config.appearance.global_hotkey { return; }
        let message = tf("The system refused the global hotkey {key}. Another program may use it.", &[("key", key)]);
        if let Some(page) = self.settings.as_mut() {
            page.notice = Some(message);
        } else if key != crate::config::Config::default().appearance.global_hotkey {
            self.toast(message, std::time::Duration::from_secs(6));
        }
        self.dirty = true;
    }

    pub fn settings_file_error(&mut self, error: &str) {
        self.settings_notice(tf("Could not open the defaults: {error}", &[("error", error)]));
    }

    pub(crate) fn open_settings(&mut self) {
        use crate::app::{Tab, SETTINGS_PANE};
        self.overlay = None;
        match self.tabs.iter().position(|t| t.focus == SETTINGS_PANE) {
            Some(i) => self.active = i,
            None => {
                let at = self.tab_insert_index(false);
                self.tabs.insert(at, Tab::new(crate::panes::Node::Leaf(SETTINGS_PANE), SETTINGS_PANE));
                self.active = at;
            }
        }
        if self.settings.is_none() {
            self.restore_settings_page();
        }
        self.dirty = true;
    }

    pub(crate) fn custom_profile_id(&self, name: &str) -> String {
        profile_base(&slug(name), |id| self.profiles.iter().any(|p| p.id == id))
    }

    pub(crate) fn close_settings(&mut self) {
        self.config_editor.cancel_paste();
        if !self.finish_inline_edit() { return; }
        self.settings = None;
        self.settings_stash = None;
        if let Some(i) = self.tabs.iter().position(|t| t.focus == crate::app::SETTINGS_PANE) {
            self.remove_tab(i);
        }
        self.dirty = true;
    }

    pub fn settings_geometry(&self) -> Option<SettingsGeometry> {
        self.settings.as_ref().map(|p| geometry(self.chrome.content, self.ui(), p))
    }

    fn settings_target(&self) -> Option<SettingsGeometry> {
        let page = self.settings.as_ref()?;
        Some(page_geometry(self.chrome.content, self.ui(), page, Some(page.scroll)))
    }

    pub(crate) fn presented_settings(&self) -> Option<SettingsGeometry> {
        let page = self.settings.as_ref()?;
        let Some((visible, max, at)) = self.list_motion.settings.last_frame(page.scroll) else { return self.settings_target() };
        let mut geo = page_geometry(self.chrome.content, self.ui(), page, Some(visible));
        if max != (geo.height - geo.list.h).max(0.0) { return self.settings_target(); }
        geo.present_rows(page, visible, at, self.animations());
        Some(geo)
    }

    pub(crate) fn settings_viewport(&self, now: std::time::Instant) -> Option<SettingsGeometry> {
        let page = self.settings.as_ref()?;
        let visible = self.list_motion.settings.visible(page.scroll, now);
        Some(page_geometry(self.chrome.content, self.ui(), page, Some(visible)))
    }

    pub(crate) fn settings_row_tops(&self) -> Vec<(String, f32)> {
        let Some(page) = self.settings.as_ref() else { return Vec::new() };
        let geo = page_geometry(self.chrome.content, self.ui(), page, None);
        geo.rows.iter().filter_map(|row| match row.kind {
            RowKind::Item(n) => page.shown.get(n).map(|&item| (page.row_key(item), row.rect.y)),
            RowKind::Section(_) => None,
        }).collect()
    }

    pub(crate) fn slide_settings_rows(&mut self, before: Vec<(String, f32)>) {
        let animate = self.animations();
        let now = self.clock();
        let after = self.settings_row_tops();
        let Some(page) = self.settings.as_mut() else { return };
        let before: std::collections::HashMap<_, _> = before.into_iter().collect();
        let offsets: std::collections::HashMap<_, _> = after.into_iter().filter_map(|(key, y)| {
            let offset = before.get(&key)? - y;
            (offset.abs() > 0.5).then_some((key, offset))
        }).collect();
        page.row_shift = (animate && !offsets.is_empty()).then_some(RowShift { offsets, since: now });
        self.dirty = true;
    }

    pub fn setting_options(&self, control: Control) -> Vec<(String, String)> {
        match control {
            Control::Choice(list) => list.iter().map(|(v, l)| ((*v).to_owned(), t(l).to_owned())).collect(),
            Control::Schemes => self.scheme_names().into_iter().map(|n| (n.clone(), n)).collect(),
            Control::Profiles => {
                let fallback;
                let rows = if let Some(page) = &self.settings { &page.profiles } else { fallback = self.profile_rows(); &fallback };
                std::iter::once((String::new(), t("First available").into())).chain(rows.iter().filter(|p| !p.hidden).map(|p| (p.id.clone(), p.name.clone()))).collect()
            }
            _ => Vec::new(),
        }
    }

    pub fn setting_text(&self, setting: &Setting) -> String {
        self.setting_text_from(setting, &mut ConfigValues::new(&self.config))
    }

    pub(crate) fn setting_text_from(&self, setting: &Setting, values: &mut ConfigValues) -> String {
        match setting.control {
            Control::ReadOnly(Info::ConfigPath) => return self.config_path.as_deref().unwrap_or_else(|| t("Config folder unavailable")).to_owned(),
            Control::ReadOnly(Info::ConfigStatus) if self.config_encrypted => return t("Encrypted").to_owned(),
            Control::ReadOnly(Info::ConfigStatus) => return match &self.config_status {
                Some(Err(error)) => error,
                _ if self.invalid_quick_pattern.is_some() => return tf("Invalid quick select pattern: {pattern}", &[("pattern", self.invalid_quick_pattern.as_deref().unwrap_or_default())]),
                _ if !self.config.hotkeys.misplaced_is_empty() => return self.config.hotkeys.reporting_warnings().collect::<Vec<_>>().join("\n"),
                Some(Ok(())) => t("The config file is valid"),
                None if self.config_path.is_none() => t("Config folder unavailable"),
                None => t("Checking the config file…"),
            }.to_owned(),
            Control::ReadOnly(Info::SshProfiles) => return t("Configure individual connections in Profiles and connections.").into(),
            Control::ReadOnly(Info::SyncStatus) => return self.sync_status_text(),
            Control::Text if setting.key == "sync.name" => return self.config.sync.name(&self.sync_view.machine).into(),
            _ => {}
        }
        let value = values.displayed(setting.key);
        match (setting.control, value.as_deref()) {
            (Control::Toggle, Some(Value::Boolean(on))) => if *on { t("On") } else { t("Off") }.to_owned(),
            (Control::Number { .. }, Some(Value::Integer(n))) => n.to_string(),
            (Control::Number { .. }, Some(Value::Float(f))) => number_text(*f),
            (Control::Percent { .. }, Some(Value::Float(f))) => format!("{:.0}%", f * 100.0),
            (Control::Profiles, Some(Value::String(v))) if !v.is_empty() => self.profile_named(v).map_or_else(|| v.clone(), |p| p.name.clone()),
            (Control::Choice(list), Some(Value::String(v))) => list.iter().find(|(o, _)| o.eq_ignore_ascii_case(v)).map_or_else(|| v.clone(), |(_, l)| t(l).to_owned()),
            (Control::Profiles, Some(Value::String(_))) => t("First available").into(),
            (Control::Schemes, Some(Value::String(v))) => {
                if let Some(page) = &self.settings {
                    page.schemes.iter().find(|row| row.name.eq_ignore_ascii_case(v)).map_or_else(|| v.clone(), |row| row.name.clone())
                } else {
                    self.setting_options(setting.control).into_iter().find(|(o, _)| o.eq_ignore_ascii_case(v)).map(|(_, l)| l).unwrap_or_else(|| v.clone())
                }
            }
            (Control::Table | Control::StringList, Some(value)) => format_list(setting, value),
            (_, Some(Value::String(v))) => v.clone(),
            (_, Some(Value::Boolean(b))) => b.to_string(),
            _ => String::new(),
        }
    }

    pub(crate) fn setting_enabled(&self, setting: &Setting) -> bool {
        match setting.key {
            "appearance.background-blur" => self.config.appearance.opacity < 1.0,
            "builtin-profiles.show" => true,
            key if key.starts_with("builtin-profiles.") => self.config.builtin_profiles.show,
            _ => true,
        }
    }

    pub fn set_restart_baseline(&mut self, baseline: RestartSettings) {
        self.restart_baseline = baseline;
        self.update_restart_pending();
    }

    fn restart_pending(&self) -> bool {
        !self.config.read_only() && self.restart_baseline != RestartSettings::from_config(&self.config)
    }

    pub(crate) fn update_restart_pending(&mut self) {
        let pending = self.restart_pending();
        for page in [&mut self.settings, &mut self.settings_stash].into_iter().flatten() {
            page.restart_pending = pending;
            page.selected = page.selected.min(page.shown.len().saturating_sub(usize::from(!pending)));
        }
    }

    pub fn restart_failed(&mut self, error: &str) {
        self.toast(tf("Could not restart Aster: {error}", &[("error", error)]), std::time::Duration::from_secs(6));
    }

    pub fn shortcut_text(&self, action: Action) -> String {
        let all: Vec<String> = self.keymap.bindings_of(&action).map(format_binding).collect();
        if all.is_empty() {
            t("None").to_owned()
        } else {
            all.join(", ")
        }
    }

    fn set_shortcuts(&mut self, action: Action, bindings: Option<Vec<String>>) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        let mut config = self.config.clone();
        let reset = bindings.is_none();
        match bindings {
            Some(b) => {
                config.hotkeys.insert(action.id(), b);
            }
            None => {
                config.hotkeys.remove(&action.id());
            }
        }
        if config != self.config {
            self.set_config(config);
            if reset && self.config.defined_below(&["hotkeys".to_owned(), action.id()]) {
                let defaults = self.keymap.bindings_of(&action).map(format_binding).collect();
                let mut config = self.config.clone();
                config.hotkeys.insert(action.id(), defaults);
                self.set_config(config);
            }
            self.push_save_config();
        }
    }

    fn finish_shortcut_capture(&mut self) {
        let Some(Capture { action, target, chords, .. }) = self.settings.as_mut().and_then(|p| p.capture.take()) else { return };
        self.dirty = true;
        if self.config.read_only() {
            if let Some(page) = self.settings.as_mut() { page.capture = None; }
            return self.warn_read_only_config();
        }
        let current: Vec<_> = self.keymap.bindings_of(&action).cloned().collect();
        let Some(bindings) = target.updated(&current, &chords) else {
            self.settings.as_mut().unwrap().notice = Some(t("Shortcut changed. Select again.").into());
            return;
        };
        let Some(text) = crate::shortcut_capture::capture_text(&chords) else {
            self.settings.as_mut().unwrap().notice = Some(t("This shortcut cannot be saved. Choose another.").into());
            return;
        };
        let mut taken = Vec::new();
        let mut config = self.config.clone();
        for other in self.keymap.actions_for_binding(&chords).filter(|o| **o != action).collect::<BTreeSet<_>>() {
            let current: Vec<String> = self.keymap.bindings_of(other).map(format_binding).collect();
            if current.contains(&text) {
                config.hotkeys.insert(other.id(), current.into_iter().filter(|b| *b != text).collect());
                taken.push(other.label());
            }
        }
        if bindings != current { config.hotkeys.insert(action.id(), bindings.iter().map(format_binding).collect()); }
        if config != self.config {
            self.set_config(config);
            self.push_save_config();
        }
        if let Some(page) = self.settings.as_mut() {
            page.capture = None;
            page.notice = (!taken.is_empty()).then(|| tf("{shortcut} was taken from {actions}", &[("shortcut", &text), ("actions", &taken.join(", "))]));
        }
    }

    fn capture_key(&mut self, key: Key, mods: Mods) {
        let now = self.clock();
        let Some(capture) = self.settings.as_mut().and_then(|p| p.capture.as_mut()) else { return };
        match capture.press(Chord { key, mods }, now) {
            CaptureOutcome::Save => self.finish_shortcut_capture(),
            CaptureOutcome::Cancel => self.settings.as_mut().unwrap().capture = None,
            CaptureOutcome::Continue => self.schedule_timer(),
        }
        self.dirty = true;
    }

    pub(crate) fn shortcut_capture_deadline(&self) -> Option<std::time::Instant> {
        self.settings.as_ref()?.capture.as_ref()?.deadline
    }

    pub(crate) fn expire_shortcut_capture(&mut self, now: std::time::Instant) {
        if self.shortcut_capture_deadline().is_some_and(|deadline| now >= deadline) { self.finish_shortcut_capture(); }
    }

    pub(crate) fn apply_setting(&mut self, key: &str, value: Value) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        if key == "vault.encrypt-config" {
            if let Some(on) = value.as_bool().filter(|on| *on != self.config.vault.encrypt_config) {
                self.open_vault_dialog(DialogKind::Protect(on));
            }
            return;
        }
        if key == "sync.name" && value.as_str().is_some_and(|name| !name.is_empty() && !crate::sync::valid_name(name)) {
            if let Some(page) = self.settings.as_mut() { page.notice = Some(crate::sync::Issue::Name.message()); }
            self.dirty = true;
            return;
        }
        if let Ok(mut config) = set(&self.config, key, value) {
            if config != self.config {
                let store_changed = !config.sync.same_store(&self.config.sync);
                if !config.sync.same_target(&self.config.sync) {
                    config.sync.last_synced = 0;
                }
                self.set_config(config);
                self.push_save_config();
                if store_changed { self.refresh_sync_page(); }
            }
        }
        self.dirty = true;
    }

    fn adjust_setting(&mut self, setting: &Setting, delta: i32) {
        if !self.setting_enabled(setting) { return; }
        if delta == 0 && setting.control.dropdown() { return self.open_choice_menu(setting); }
        if is_font_weight(setting.key) {
            self.open_choice_menu(setting);
            let Some(menu) = self.settings.as_ref().and_then(|page| page.choice_menu.as_ref()) else { return };
            let next = menu.index.saturating_add_signed(delta as isize).min(menu.len() - 1);
            if next != menu.index { self.accept_choice(next); }
            return;
        }
        match setting.control {
            Control::Toggle => {
                let on = if delta == 0 { get(&self.config, setting.key).and_then(|v| v.as_bool()) != Some(true) } else { delta > 0 };
                self.apply_setting(setting.key, Value::Boolean(on));
            }
            Control::Choice(_) | Control::Schemes | Control::Profiles => {
                let options = self.setting_options(setting.control);
                if options.is_empty() {
                    return;
                }
                let current = match get(&self.config, setting.key) {
                    Some(Value::String(v)) => options.iter().position(|(o, _)| o.eq_ignore_ascii_case(&v)),
                    _ => None,
                };
                let n = options.len() as i32;
                let next = match current {
                    Some(at) => (at as i32 + if delta < 0 { -1 } else { 1 }).rem_euclid(n),
                    None => 0,
                } as usize;
                self.apply_setting(setting.key, Value::String(options[next].0.clone()));
            }
            Control::Number { step, .. } | Control::Percent { step, .. } => {
                let now = match get(&self.config, setting.key) {
                    Some(Value::Integer(n)) => n as f64,
                    Some(Value::Float(f)) => f,
                    _ => return,
                };
                self.set_number(setting, now + step * delta as f64);
            }
            Control::Text | Control::Color | Control::StringList | Control::Table | Control::Font { .. } => self.begin_edit(),
            Control::Run { action: Action::CheckForUpdates, .. } if self.settings.as_ref().is_some_and(SettingsPage::application_page) => self.application_update(),
            Control::Run { action, .. } => self.run(action.clone()),
            Control::ReadOnly(_) => {}
        }
    }

    pub fn set_font_faces(&mut self, family: String, faces: Vec<crate::font_faces::FontFace>) {
        if self.font_faces.as_ref().is_none_or(|(requested, _)| requested != &family) { return; }
        self.font_faces = Some((family, Some(faces)));
        if let Some(setting) = self.settings.as_ref().filter(|p| p.choice_menu.is_some()).and_then(|p| p.current()).filter(|s| is_font_weight(s.key)) {
            self.open_choice_menu(setting);
            self.dirty = true;
        }
    }

    pub fn font_faces_failed(&mut self, family: &str, error: &str) {
        if self.font_faces.take_if(|(requested, _)| requested == family).is_none() { return; }
        let message = tf("Cannot list the styles of {family}: {error}", &[("family", family), ("error", error)]);
        if let Some(page) = self.settings.as_mut() {
            page.notice = Some(message);
        } else {
            self.toast(message, crate::app::TOAST);
        }
        self.dirty = true;
    }

    fn open_choice_menu(&mut self, setting: &Setting) {
        let current = get(&self.config, setting.key);
        let mut numbers = None;
        let (options, index) = if is_font_weight(setting.key) {
            let terminal = &self.config.terminal;
            let stretch = terminal.stretch_value();
            let family = if setting.key == "terminal.font-weight-bold" && !terminal.font_bold.is_empty() { &terminal.font_bold } else { &terminal.font };
            if self.font_faces.as_ref().is_none_or(|(requested, _)| requested != family) {
                self.font_faces = Some((family.clone(), None));
                self.push(Effect::ListFontFaces(family.clone()));
            }
            let faces = self.font_faces.as_ref().and_then(|(_, faces)| faces.as_deref());
            let weight = current.as_ref().and_then(Value::as_integer).unwrap_or(400) as u16;
            let weights = crate::font_faces::weights(faces.unwrap_or_default(), weight, stretch);
            let index = weights.iter().position(|&(w, _)| w == weight).unwrap_or_default();
            (weights.into_iter().map(|(w, installed)| {
                let value = w.to_string();
                let label = if installed || faces.is_none() { value } else { tf("{weight} (not in this font)", &[("weight", &value)]) };
                (Value::Integer(i64::from(w)), label)
            }).collect(), index)
        } else if let Some((min, max, step)) = setting.control.number() {
            let integer = matches!(current, Some(Value::Integer(_)));
            let now = match current { Some(Value::Integer(n)) => n as f64, Some(Value::Float(n)) => n, _ => min };
            let steps = ((max - min) / step).ceil() as usize;
            numbers = Some(NumberOptions { min, max, step, steps, integer, percent: matches!(setting.control, Control::Percent { .. }) });
            (Vec::new(), (((now - min) / step).round() as usize).min(steps))
        } else {
            let options = self.setting_options(setting.control);
            let index = current.as_ref().and_then(Value::as_str).and_then(|v| options.iter().position(|(option, _)| option.eq_ignore_ascii_case(v))).unwrap_or_default();
            (options.into_iter().map(|(value, label)| (Value::String(value), label)).collect::<Vec<_>>(), index)
        };
        if numbers.is_none() && options.is_empty() { return; }
        self.reveal_selected();
        self.list_motion.settings = Default::default();
        if let Some(page) = self.settings.as_mut() {
            page.choice_menu = Some(ChoiceMenu { options, numbers, index, first: index.saturating_sub(3) });
        }
    }

    fn step_choice_menu(&mut self, delta: isize) {
        let visible = self.settings_geometry().map_or(1, |geo| geo.suggestions.len().max(1));
        if let Some(menu) = self.settings.as_mut().and_then(|page| page.choice_menu.as_mut()) {
            menu.index = menu.index.saturating_add_signed(delta).min(menu.len() - 1);
            menu.first = menu.first.min(menu.index).max((menu.index + 1).saturating_sub(visible));
        }
    }

    fn accept_choice(&mut self, index: usize) {
        let Some(page) = self.settings.as_mut() else { return };
        let Some(menu) = page.choice_menu.take() else { return };
        if let Some((setting, value)) = page.current().zip(menu.value(index)) {
            if self.setting_enabled(setting) { self.apply_setting(setting.key, value); }
        }
    }

    fn choice_menu_key(&mut self, key: Key) -> bool {
        let Some(page) = self.settings.as_mut() else { return false };
        let Some(index) = page.choice_menu.as_ref().map(|menu| menu.index) else { return false };
        match key {
            Key::Escape | Key::Tab => page.choice_menu = None,
            Key::Enter => self.accept_choice(index),
            Key::Up => self.step_choice_menu(-1),
            Key::Down => self.step_choice_menu(1),
            Key::PageUp => self.step_choice_menu(-8),
            Key::PageDown => self.step_choice_menu(8),
            Key::Home => self.step_choice_menu(isize::MIN),
            Key::End => self.step_choice_menu(isize::MAX),
            Key::Backspace if page.current().is_some_and(|setting| setting.control.number().is_some()) => {
                page.choice_menu = None;
                page.editing = page.current().map(|s| InlineEdit::setting(&self.config, s.key, String::new()));
            }
            _ => {}
        }
        true
    }

    fn set_number(&mut self, setting: &Setting, wanted: f64) {
        let Some((min, max, step)) = setting.control.number() else { return };
        if !wanted.is_finite() { return; }
        let snapped = ((wanted / step).round() * step).clamp(min, max);
        let value = match get(&self.config, setting.key) {
            Some(Value::Integer(_)) => Value::Integer(snapped.round() as i64),
            _ => Value::Float((snapped * 1000.0).round() / 1000.0),
        };
        self.apply_setting(setting.key, value);
    }

    fn begin_edit(&mut self) {
        let Some(setting) = self.settings.as_ref().and_then(|p| p.current()) else { return };
        let text = match setting.control {
            Control::Number { .. } | Control::Percent { .. } | Control::Text | Control::Color | Control::StringList | Control::Table | Control::Font { .. } => self.setting_text(setting),
            _ => return,
        };
        if matches!(setting.control, Control::Font { .. }) {
            self.reveal_selected();
            self.list_motion.settings = Default::default();
        }
        if let Some(p) = self.settings.as_mut() {
            p.editing = Some(InlineEdit::setting(&self.config, setting.key, text));
            p.font_replace = matches!(setting.control, Control::Font { .. });
            p.font_matches.clear();
            p.font_index = 0;
        }
        self.filter_fonts();
        self.dirty = true;
    }

    pub fn set_font_families(&mut self, monospace: Vec<String>, all: Vec<String>) {
        self.monospace_fonts = monospace;
        self.all_fonts = all;
        self.filter_fonts();
        self.dirty = true;
    }

    pub(crate) fn filter_fonts(&mut self) {
        let Some(page) = self.settings.as_mut() else { return };
        let Some(Control::Font { monospace }) = page.current().map(|s| s.control) else { return };
        if !page.editing_current() { return; }
        let Some(InlineEdit::Setting { text, .. }) = &page.editing else { return };
        page.font_matches.clear();
        page.font_index = 0;
        let existing = page.font_replace.then_some(text.as_str()).filter(|value| !value.is_empty());
        let query = if page.font_replace { String::new() } else { text.to_lowercase() };
        let families = if monospace { &self.monospace_fonts } else { &self.all_fonts };
        page.font_matches.extend(existing.into_iter().chain(families.iter().map(String::as_str).filter(|family| {
            existing.is_none_or(|value| !family.eq_ignore_ascii_case(value)) && (query.is_empty() || family.to_lowercase().contains(&query))
        })).take(8).map(str::to_owned));
    }

    fn accept_font(&mut self, index: usize) {
        if let Some(page) = self.settings.as_mut() {
            if let Some(name) = page.font_matches.get(index) {
                if let Some(edit) = &mut page.editing { edit.text_mut().clone_from(name); }
            }
        }
        self.commit_edit();
    }

    fn finish_inline_edit(&mut self) -> bool {
        self.commit_edit();
        !self.settings.as_ref().is_some_and(|page| page.editing.is_some())
    }

    pub(crate) fn commit_edit(&mut self) {
        let unchanged = self.settings.as_ref().is_some_and(|page| {
            let Some(InlineEdit::Setting { target, text }) = &page.editing else { return false };
            page.current().is_some_and(|s| target.id == s.key && *text == self.setting_text(s))
        });
        let Some(page) = self.settings.as_mut() else { return };
        page.choice_menu = None;
        page.font_matches.clear();
        page.font_replace = false;
        if page.editing.is_none() { return; }
        if !page.editing_current() && !page.restore_edit() {
            page.notice = Some(t("This field is unavailable. Press Esc to discard the draft.").into());
            return;
        }
        let Some(InlineEdit::Setting { target, .. }) = &page.editing else {
            page.editing = None;
            return;
        };
        let Some(setting) = page.current() else { return };
        if unchanged {
            page.editing = None;
            self.dirty = true;
            return;
        }
        if target.resolve(&get(&self.config, setting.key)).is_none() {
            page.notice = Some(t("This setting changed. Press Esc to discard the draft.").into());
            return;
        }
        let Some(InlineEdit::Setting { target, text }) = page.editing.take() else { return };
        match setting.control {
            Control::Text if setting.key == "appearance.global-hotkey" && !text.trim().is_empty() && Chord::parse(text.trim()).is_none() => {
                page.notice = Some(t("Enter a shortcut such as Ctrl-` or leave the field empty").into());
                page.editing = Some(InlineEdit::Setting { target, text });
            }
            Control::Text if setting.key == "terminal.word-separator" => self.apply_setting(setting.key, Value::String(text)),
            Control::Text | Control::Font { .. } => self.apply_setting(setting.key, Value::String(text.trim().to_owned())),
            Control::Table => {
                let value = toml::from_str::<toml::Table>(&format!("tables = {text}")).ok()
                    .filter(|table| table.len() == 1).and_then(|mut t| t.remove("tables"))
                    .filter(|v| v.clone().try_into::<std::collections::BTreeMap<String, crate::key_tables::KeyTable>>()
                        .is_ok_and(|tables| tables.iter().all(|(name, table)| !name.trim().is_empty() && table.invalid().next().is_none())));
                if let Some(value) = value { self.apply_setting(setting.key, value); }
                else {
                    page.notice = Some(t("Enter named tables with valid actions and shortcuts").into());
                    page.editing = Some(InlineEdit::Setting { target, text });
                }
            }
            Control::StringList if setting.key == "terminal.font-ranges" => {
                let array = toml::from_str::<toml::Table>(&format!("ranges = {text}")).ok()
                    .filter(|table| table.len() == 1).and_then(|mut table| table.remove("ranges"))
                    .filter(|v| v.clone().try_into::<Vec<crate::font_faces::FontRange>>().is_ok_and(|ranges| ranges.iter().all(|r| r.bounds().is_some())));
                if let Some(array) = array { self.apply_setting(setting.key, array); }
                else {
                    page.notice = Some(t("Enter font ranges with valid Unicode bounds and family names").into());
                    page.editing = Some(InlineEdit::Setting { target, text });
                }
            }
            Control::StringList if setting.key == "quick-select.patterns" || (setting.key == "palette.hidden-commands" && text.trim_start().starts_with('[')) => {
                if let Some(array) = crate::setting_edit::string_array(&text) {
                    self.apply_setting(setting.key, array);
                } else {
                    page.notice = Some(if setting.key == "quick-select.patterns" { t("Enter a TOML array of quoted patterns") } else { t("Enter a TOML array of quoted command IDs") }.into());
                    page.editing = Some(InlineEdit::Setting { target, text });
                }
            }
            Control::StringList => {
                let values = text.split(',').map(str::trim).filter(|value| !value.is_empty()).map(|value| Value::String(value.to_owned())).collect();
                self.apply_setting(setting.key, Value::Array(values));
            }
            Control::Color => {
                let text = text.trim();
                if text.is_empty() || color_value(text).is_some() {
                    self.apply_setting(setting.key, Value::String(text.to_owned()));
                } else if let Some(page) = self.settings.as_mut() {
                    page.notice = Some(t("Enter a color as #RRGGBB").into());
                }
            }
            Control::Number { .. } | Control::Percent { .. } => {
                let percent = matches!(setting.control, Control::Percent { .. });
                match text.trim().trim_end_matches('%').replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite()) {
                    Some(v) => self.set_number(setting, if percent { v / 100.0 } else { v }),
                    None if text.trim().is_empty() => {}
                    None => {
                        let (min, max, _) = setting.control.number().unwrap_or_default();
                        let limit = |v: f64| if percent { format!("{:.0}%", v * 100.0) } else { number_text(v) };
                        page.notice = Some(tf("Enter a number from {min} to {max}", &[("min", &limit(min)), ("max", &limit(max))]));
                        page.editing = Some(InlineEdit::Setting { target, text });
                    }
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn activate_vault_row(&mut self, row: VaultRow) {
        let Some(page) = self.settings.as_ref() else { return };
        let kind = match row {
            VaultRow::Create => DialogKind::Create,
            VaultRow::Unlock => DialogKind::Unlock(AfterUnlock::Close),
            VaultRow::Manage => DialogKind::Manage,
            VaultRow::Import => DialogKind::Import,
            VaultRow::Entry(i) => DialogKind::Entry(page.vault.entries[i].clone()),
        };
        self.open_vault_dialog(kind);
    }

    pub(crate) fn reveal_selected(&mut self) {
        let Some(geo) = self.settings_target() else { return };
        let Some(page) = self.settings.as_mut() else { return };
        let colors = page.colors_page();
        let Some(layout) = page.row_layout.get_mut() else { return };
        let rows = &layout.rows;
        let Some(&i) = layout.item_rows.get(page.selected) else { return };
        let header = if i > 0 && matches!(rows[i - 1].kind, RowKind::Section(_)) { rows[i - 1].rect.h } else { 0.0 };
        let old_scroll = geo.scroll;
        let snapped = old_scroll.round();
        let mut row = rows[i].rect;
        row.y -= snapped;
        let top = row.y - header;
        page.scroll = old_scroll;
        if top < geo.list.y {
            page.scroll -= geo.list.y - top;
        } else if row.bottom() > geo.list.bottom() {
            page.scroll += row.bottom() - geo.list.bottom();
        }
        if colors && page.scroll > old_scroll {
            let list_top = geo.list.y + page.scroll - old_scroll + snapped;
            let first = rows.partition_point(|r| r.rect.bottom() <= list_top);
            if let Some(partial) = rows.get(first).filter(|r| r.rect.y < list_top && r.rect.bottom() <= rows[i].rect.y) {
                page.scroll += partial.rect.bottom() - list_top;
            }
        }
        page.scroll = page.scroll.clamp(0.0, (geo.height - geo.list.h).max(0.0));
    }

    fn open_settings_pages(&mut self) -> bool {
        let Some(page) = self.settings.as_ref() else { return false };
        if page.capture.is_some() || page.vault_input_interrupted || page.vault_dialog.is_some() || page.editor.is_some()
            || page.group_editor.is_some() || page.scheme_editor.is_some() || page.deleting_scheme.is_some() { return false; }
        let current = page.page;
        let Some(anchor) = self.settings_geometry().and_then(|geo| geo.page_menu) else { return false };
        if self.finish_inline_edit() { self.open_page_menu(current, anchor.x, anchor.bottom()); }
        true
    }

    pub(crate) fn settings_key(&mut self, key: Key, mods: Mods) {
        let menu_key = (key == Key::Apps && mods == Mods::NONE) || (key == Key::F(10) && mods == Mods { shift: true, ..Mods::NONE });
        if menu_key && self.open_settings_pages() { return; }
        if self.extensions_key(key, mods) { return; }
        if self.config_editor_key(key, mods) {
            self.dirty = true;
            return;
        }
        let Some(page) = self.settings.as_mut() else { return };
        self.dirty = true;
        if page.capture.is_some() {
            return self.capture_key(key, mods);
        }
        if page.vault_input_interrupted {
            if mods == Mods::NONE && matches!(key, Key::Escape | Key::Tab | Key::Enter) {
                page.cancel_vault_input();
            }
            return;
        }
        if page.vault_dialog.is_some() {
            return self.vault_dialog_key(key, mods);
        }
        if page.editor.is_some() || page.group_editor.is_some() {
            return self.profile_modal_key(key, mods);
        }
        if page.scheme_editor.is_some() {
            return self.scheme_editor_key(key, mods);
        }
        if self.choice_menu_key(key) { return; }
        if key == Key::Char('H') && mods.ctrl && self.settings.as_ref().is_some_and(|p| PAGES.get(p.page) == Some(&PROFILES) && !p.profiles_advanced && !p.editing()) {
            self.swallow_chord = Some(key);
            return self.toggle_hidden_profile_filter();
        }
        if self.scheme_bar_key(key, mods) {
            return;
        }
        if self.sync_settings_key(key, mods) { return; }
        if key == Key::F(2) && mods == Mods::NONE && self.open_scheme_editor() {
            return;
        }
        let Some(page) = self.settings.as_mut() else { return };
        match (key, page.current_item().filter(|_| !page.editing()).and_then(|item| page.vault_at(item))) {
            (Key::Delete, Some(VaultRow::Entry(i))) => {
                let entry = page.vault.entries[i].clone();
                return self.open_vault_dialog(DialogKind::Delete(entry));
            }
            (Key::Enter, Some(row)) => return self.activate_vault_row(row),
            _ => {}
        }
        if !page.editing() && page.current_item().and_then(|i| page.tree_at(i)).is_some() && self.profile_tree_key(key, mods) {
            return;
        }
        let Some(page) = self.settings.as_mut() else { return };
        let previous_scroll = page.scroll;
        if key != Key::Other {
            page.notice = None;
        }
        let first_shown = !page.focus_visible && page.selected == 0 && page.current_item().is_some_and(|i| page.tree_at(i).is_none() && page.sync_row(i).is_none());
        if matches!(key, Key::Up | Key::Down | Key::Tab | Key::PageUp | Key::PageDown | Key::Home | Key::End) {
            page.focus_visible = true;
        }
        if page.editing.is_some() {
            match key {
                Key::Escape => {
                    page.editing = None;
                    page.font_matches.clear();
                    page.font_replace = false;
                }
                Key::Up | Key::Down if !page.font_matches.is_empty() => {
                    page.font_index = if key == Key::Up { page.font_index.saturating_sub(1) } else { (page.font_index + 1).min(page.font_matches.len() - 1) };
                }
                Key::Enter if !page.font_matches.is_empty() => {
                    let index = page.font_index;
                    self.accept_font(index);
                }
                Key::Enter | Key::Tab => self.commit_edit(),
                Key::Backspace => {
                    let replace = std::mem::take(&mut page.font_replace);
                    if let Some(t) = page.editing.as_mut().map(InlineEdit::text_mut) {
                        if mods.ctrl || replace {
                            t.clear();
                        } else {
                            t.pop();
                        }
                    }
                    self.filter_fonts();
                }
                Key::Char('V') if mods.ctrl => self.request_paste(),
                _ => {}
            }
            return;
        }
        let current = page.current();
        if let Some(action) = page.current_shortcut().filter(|_| shortcut_edit_key(key, mods)) {
            match key {
                Key::Enter | Key::Insert => {
                    page.capture = Some(Capture::new(action, if key == Key::Insert { Target::Add } else { Target::Replace }));
                    return;
                }
                Key::Delete if mods.shift => return self.set_shortcuts(action, None),
                Key::Delete => return self.set_shortcuts(action, Some(Vec::new())),
                _ => {}
            }
        }
        match key {
            Key::Down if mods.alt => {
                if let Some(setting) = current.filter(|setting| setting.control.dropdown()) { self.adjust_setting(setting, 0); }
            }
            Key::F(2) if mods == Mods::NONE => {
                if current.is_some_and(|setting| setting.control.number().is_some() && self.setting_enabled(setting)) { self.begin_edit(); }
            }
            Key::Escape if !page.query.is_empty() => {
                page.query.clear();
                page.refilter();
                self.list_motion.settings = Default::default();
            }
            Key::Escape => return self.close_settings(),
            Key::Up => page.step(-1),
            Key::Down | Key::Tab if first_shown => {}
            Key::Down | Key::Tab => page.step(1),
            Key::PageUp if mods.ctrl => {
                let k = (page.page + PAGES.len() - 1) % PAGES.len();
                return self.show_settings_page(k);
            }
            Key::PageDown if mods.ctrl => {
                let k = (page.page + 1) % PAGES.len();
                return self.show_settings_page(k);
            }
            Key::PageUp => page.step(-6),
            Key::PageDown => page.step(6),
            Key::Home => page.step(isize::MIN / 2),
            Key::End => page.step(isize::MAX / 2),
            Key::Backspace => {
                if mods.ctrl {
                    page.query.clear();
                } else {
                    page.query.pop();
                }
                page.focus_visible = false;
                page.refilter();
                self.list_motion.settings = Default::default();
            }
            Key::Enter => {
                if page.restart_pending && page.selected == page.shown.len() {
                    self.push(Effect::Restart);
                } else if let Some(s) = current {
                    self.adjust_setting(s, 0);
                } else if let Some(scheme) = page.current_item().and_then(|i| page.scheme_at(i)) {
                    let name = scheme.name.clone();
                    self.apply_settings_scheme(name);
                }
            }
            Key::Left | Key::Right if mods.ctrl && !page.searching() && PAGES[page.page] == PROFILES => {
                return self.show_profiles_tab(key == Key::Right);
            }
            Key::Left | Key::Right => {
                if let Some(s) = current {
                    self.adjust_setting(s, if key == Key::Left { -1 } else { 1 });
                }
            }
            Key::Char('V') if mods.ctrl => self.request_paste(),
            _ => {}
        }
        self.reveal_selected();
        if crate::list_motion::scroll_key(key) {
            let (animate, now) = (self.animations(), self.clock());
            if let Some(page) = self.settings.as_ref() {
                self.list_motion.settings.retarget(previous_scroll, page.scroll, animate, now);
            }
        }
    }

    pub(crate) fn settings_text(&mut self, text: &str) {
        if self.vault_dialog_text(text) { return; }
        let Some(page) = self.settings.as_ref() else { return };
        if page.vault_input_interrupted || page.deleting_scheme.is_some() { return; }
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return;
        }
        if self.extensions_text(&clean) { return; }
        if self.config_editor_text(&clean) { return; }
        let Some(page) = self.settings.as_mut() else { return };
        if let Some(editor) = page.scheme_editor.as_mut() {
            editor.insert(&clean);
            self.dirty = true;
            return;
        }
        if let Some(editor) = page.editor.as_mut() {
            editor.insert(&clean);
            self.dirty = true;
            return;
        }
        if let Some(group) = page.group_editor.as_mut() {
            if matches!(group.focus, 0 | 2 | 3) {
                group.fields[group.focus].push_str(&clean);
                group.error.clear();
            }
            self.dirty = true;
            return;
        }
        let numeric = page.current().is_some_and(|setting| setting.control.number().is_some());
        if let Some(menu) = &page.choice_menu {
            let index = menu.index;
            if numeric && clean.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '%')) {
                page.choice_menu = None;
                page.editing = page.current().map(|s| InlineEdit::setting(&self.config, s.key, clean));
            } else {
                let prefix = clean.to_lowercase();
                let len = menu.options.len();
                if let Some(next) = (1..=len).map(|step| (index + step) % len).find(|&i| menu.options[i].1.to_lowercase().starts_with(&prefix)) {
                    self.step_choice_menu(next as isize - index as isize);
                }
            }
            self.dirty = true;
            return;
        }
        match page.editing.as_mut() {
            Some(edit) => {
                let buffer = edit.text_mut();
                if std::mem::take(&mut page.font_replace) { buffer.clear(); }
                buffer.push_str(&clean);
                self.filter_fonts();
            }
            None => {
                page.query.push_str(&clean);
                page.focus_visible = false;
                page.refilter();
                self.list_motion.settings = Default::default();
            }
        }
        self.dirty = true;
    }

    fn settings_scrollbar(&self, geo: &SettingsGeometry) -> Option<(Scrollbar, f32)> {
        let page = self.settings.as_ref()?;
        let scale = self.ui();
        if page.extensions_page() {
            let layout = page.extensions.layout(geo.list, scale, &self.extension_rows(page));
            return Some((layout.scrollbar?, page.extensions.scroll.clamp(0.0, layout.maximum)));
        }
        if self.config_editor_layout().is_some() || page.vault_dialog.is_some() || page.editor.is_some()
            || page.group_editor.is_some() || page.scheme_editor.is_some()
        {
            return None;
        }
        let bar = geo.scrollbar(scale)?;
        let visible = self.list_motion.settings.presented(page.scroll, bar.maximum).clamp(0.0, bar.maximum);
        Some((bar, visible))
    }

    fn set_settings_scroll(&mut self, value: f32) {
        if let Some(page) = self.settings.as_mut() {
            if page.extensions_page() {
                page.extensions.scroll = value;
            } else {
                page.scroll = value;
                self.list_motion.settings = Default::default();
            }
            self.dirty = true;
        }
    }

    fn start_settings_scrollbar(&mut self, geo: &SettingsGeometry, x: f32, y: f32) -> bool {
        let Some((bar, scroll)) = self.settings_scrollbar(geo).filter(|(bar, _)| bar.track.contains(x, y)) else { return false };
        let thumb = bar.thumb(scroll);
        let (grab, next) = if y >= thumb.y && y < thumb.bottom() {
            (y - bar.thumb_top(scroll), scroll)
        } else {
            (thumb.h / 2.0, bar.scroll_at(y, thumb.h / 2.0))
        };
        self.set_settings_scroll(next);
        self.drag = Drag::SettingsScrollbar { page: self.settings.as_ref().unwrap().page, grab };
        true
    }

    pub(crate) fn drag_settings_scrollbar(&mut self, page: usize, grab: f32, y: f32) {
        if self.settings.as_ref().is_none_or(|settings| settings.page != page) {
            self.drag = Drag::None;
            return;
        }
        if let Some((bar, _)) = self.settings_viewport(self.clock()).and_then(|geo| self.settings_scrollbar(&geo)) {
            self.set_settings_scroll(bar.scroll_at(y, grab));
        }
    }

    pub(crate) fn settings_click(&mut self, x: f32, y: f32) {
        let Some(geo) = self.presented_settings() else { return };
        let scale = self.ui();
        self.dirty = true;
        if self.vault_dialog_click(geo.page, x, y) || self.profile_modal_click(geo.page, x, y) || self.scheme_editor_click(geo.page, x, y) { return; }
        if geo.scheme_bar.is_some_and(|bar| self.scheme_edit_click(bar, x, y)) { return; }
        if geo.scheme_bar.is_some_and(|bar| self.scheme_bar_click(bar, x, y)) { return; }
        if let Some(page) = self.settings.as_mut() {
            page.capture = None;
            page.vault_input_interrupted = false;
            page.focus_visible = false;
        }
        if let Some(&(index, _)) = geo.suggestions.iter().find(|(_, r)| r.contains(x, y)) {
            return if self.settings.as_ref().is_some_and(|page| page.choice_menu.is_some()) { self.accept_choice(index) } else { self.accept_font(index) };
        }
        if geo.show_hidden.is_some_and(|r| r.contains(x, y)) { return self.toggle_hidden_profile_filter(); }
        if geo.field.contains(x, y) {
            self.extension_search_focus();
            self.config_editor.focus = None;
            self.config_editor.cancel_paste();
            if !self.finish_inline_edit() { return; }
            if geo.clear.contains(x, y) {
                if let Some(page) = self.settings.as_mut().filter(|page| !page.query.is_empty()) {
                    self.primary.reset_field();
                    page.query.clear();
                    if page.extensions_page() { page.extensions.scroll = 0.0; page.extensions.focus = None; }
                    else { page.refilter(); self.list_motion.settings = Default::default(); }
                }
            }
            return;
        }
        if geo.page_menu.is_some_and(|r| r.contains(x, y)) {
            self.open_settings_pages();
            return;
        }
        if geo.restart.is_some_and(|r| r.contains(x, y)) {
            if !self.finish_inline_edit() { return; }
            if self.restart_pending() { self.push(Effect::Restart); }
            return;
        }
        if let Some(k) = geo.pages.iter().position(|r| r.contains(x, y)) {
            if !self.finish_inline_edit() { return; }
            return self.show_settings_page(k);
        }
        if let Some(k) = geo.profile_tabs.and_then(|tabs| tabs.iter().position(|r| r.contains(x, y))) {
            return self.show_profiles_tab(k == 1);
        }
        if self.start_settings_scrollbar(&geo, x, y) { return; }
        if !geo.list.contains(x, y) {
            return self.commit_edit();
        }
        if self.extensions_click(geo.list, x, y) || self.config_editor_click(x, y) { return; }
        let Some(row) = geo.rows.iter().rev().find(|r| r.rect.contains(x, y)).copied() else { return self.commit_edit() };
        let n = match row.kind {
            RowKind::Item(n) => n,
            RowKind::Section(_) => return self.commit_edit(),
        };
        let editing_same = self.settings.as_ref().is_some_and(|p| p.selected == n && p.editing_current());
        let menu_same = self.settings.as_ref().is_some_and(|p| p.selected == n && p.choice_menu.is_some());
        let item = self.settings.as_ref().and_then(|p| p.shown.get(n).copied());
        if self.sync_settings_click(item, row, x, y, editing_same) { return; }
        if editing_same && row.control.contains(x, y) { return; }
        if !self.finish_inline_edit() { return; }
        if menu_same && row.control.contains(x, y) { return; }
        let Some(page) = self.settings.as_mut() else { return };
        let Some(n) = page.shown.iter().position(|i| Some(*i) == item) else { return };
        page.selected = n;
        page.notice = None;
        let item = page.shown[n];
        if let Some(row) = page.vault_at(item) {
            return self.activate_vault_row(row);
        }
        if let Some(scheme) = page.scheme_at(item) {
            let name = scheme.name.clone();
            return self.apply_settings_scheme(name);
        }
        if page.tree_at(item).is_some() {
            page.deleting = None;
            return self.profile_tree_click(item, row.rect, x, y);
        }
        if let Some(action) = page.shortcut(page.shown[n]) {
            let (dx, dy) = (x - row.rect.x, y - row.rect.y);
            let mut target = Target::Replace;
            if let Some(layout) = page.shortcut_rows.get(&item) {
                if dx >= 14.0 * scale && dx <= 14.0 * scale + layout.id_width && dy >= layout.hint_top && dy <= layout.hint_top + 16.0 * scale {
                    self.push(Effect::SetClipboard(self.redact_output(action.id())));
                    return self.toast(t("Action ID copied").into(), std::time::Duration::from_secs(2));
                }
                if let Some((i, (_, chip))) = layout.chips.iter().enumerate().find(|(_, (_, chip))| chip.contains(dx, dy)) {
                    let mut keys: Vec<_> = self.keymap.bindings_of(&action).map(format_binding).collect();
                    if i < keys.len() {
                        if dx >= chip.right() - 18.0 * scale {
                            keys.remove(i);
                            return self.set_shortcuts(action, Some(keys));
                        }
                        let revision = self.keymap.bindings_of(&action).nth(i).unwrap().clone();
                        target = Target::Chip(crate::ui_target::Target { id: i, revision });
                    }
                }
            }
            page.capture = Some(Capture::new(action, target));
            return;
        }
        let setting = &SETTINGS[page.shown[n]];
        if setting.control.whole_card() && self.drag == Drag::None { self.drag = Drag::SettingsCard(item); }
        if row.control.contains(x, y) || setting.control.whole_card() { self.adjust_setting(setting, 0); }
    }

    pub(crate) fn settings_wheel(&mut self, dy: f32, pixels: Option<f32>) {
        if self.settings.as_ref().is_some_and(|page| page.choice_menu.is_some()) {
            let steps = pixels.map_or(dy * 3.0, |pixels| pixels / (26.0 * self.ui()));
            self.step_choice_menu(-((steps.signum() * steps.abs().ceil()) as isize));
            self.dirty = true;
            return;
        }
        if self.vault_dialog_wheel(dy) || self.config_editor_wheel(dy) || self.profile_modal_wheel(dy) { return; }
        let Some(geo) = self.settings_target() else { return };
        if self.scheme_editor_wheel(geo.page, dy) { return; }
        if self.extensions_scroll(geo.list, -dy * 60.0 * self.ui()) { return; }
        let step = 60.0 * self.ui();
        let (animate, now) = (self.animations(), self.clock());
        let Some(page) = self.settings.as_mut() else { return };
        let animate = animate && !page.editing();
        page.scroll = self.list_motion.settings.wheel(geo.scroll, (geo.height - geo.list.h).max(0.0), dy * step, pixels, animate, now);
        self.dirty = true;
    }
}

pub fn explorer_label() -> &'static str {
    t("Open in Aster")
}

pub fn explorer_paste_label() -> &'static str {
    t("Paste path")
}

pub(crate) const TRAY_MENU: [(&str, Action); 2] = [("New window", Action::NewWindow), ("Quit", Action::Quit)];

pub fn restart_pending_launch() -> &'static str {
    t("A launch is pending. Try restarting again after it opens.")
}

pub fn restart_unsaved() -> &'static str {
    t("Save the settings before restarting")
}

pub fn tray_menu_labels() -> [&'static str; 2] {
    TRAY_MENU.map(|(label, _)| t(label))
}

#[cfg(test)]
#[path = "../test/settings.rs"]
mod tests;
