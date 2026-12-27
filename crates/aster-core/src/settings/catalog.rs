use crate::keymap::Action;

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
pub(super) enum Os { Windows, Linux }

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

    pub(super) fn supported(&self, os: Os, tray: bool) -> bool {
        self.os.is_none_or(|required| required == os) && (self.key != "appearance.tray" || tray)
    }
}

const fn restart(setting: Setting) -> Setting {
    Setting { restart: true, ..setting }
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

    pub(crate) fn editable(self) -> bool {
        self.number().is_some() || matches!(self, Self::Text | Self::Color | Self::StringList | Self::Table | Self::Font { .. })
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
        "sync.name" | "ssh.agent-pipe" | "action.open-repository" => "\u{E8EC}",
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

pub(super) const TERMINAL: &str = "Terminal";
const INPUT: &str = "Clipboard and mouse";
pub(super) const SEARCH: &str = "Search";
pub(super) const APPEARANCE: &str = "Appearance";
pub(super) const WINDOW: &str = "Window";
pub(crate) const COLORS: &str = "Color scheme";
const DOCK: &str = "Docked window";
pub(super) const VAULT: &str = "Vault";
pub(crate) const SYNC: &str = "Config sync";
pub(super) const SSH: &str = "SSH";
pub(crate) const SYSTEM: &str = "Application";
pub(super) const APPLICATION_SETTINGS: &str = "Application settings";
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
    item(TERMINAL, "terminal.scrollback-lines", "Scrollback", "Lines kept above the screen", Control::Number { min: 0.0, max: crate::config::MAX_SCROLLBACK_LINES as f64, step: 1000.0 }).details("Choose how many lines you can scroll back in each pane. A larger buffer keeps more output available for selection and uses more memory."),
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
    item(SYNC, "sync.backend", "Sync backend", "Choose where to store configuration snapshots", Control::Choice(crate::sync_settings::BACKENDS)).details("Snapshots are readable text even when the entire config is encrypted. Only the vault data inside them stays encrypted."),
    item(SYNC, "sync.folder", "Folder path", "Existing folder that will hold the snapshots", Control::Text),
    item(SYNC, "sync.url", "HTTPS URL", "Address of the configuration snapshot", Control::Text),
    item(SYNC, "sync.repository", "Repository URL", "Remote Git repository for the snapshots", Control::Text),
    item(SYNC, "info.sync-status", "Sync status", "Connection and last sync result", Control::ReadOnly(Info::SyncStatus)),
    item(SYNC, "sync.name", "Config name", "Name to sync automatically. Uses the computer name when empty.", Control::Text),
    item(SYNC, "sync.automatic", "Sync automatically", "Sync on startup and every minute while Aster is running", Control::Toggle),
    item(SYNC, "sync.parts.shortcuts", "Keyboard shortcuts", "Include key bindings, key tables and macros", Control::Toggle),
    item(SYNC, "sync.parts.appearance", "Appearance", "Include colors, fonts and window preferences", Control::Toggle),
    item(SYNC, "sync.parts.profiles", "Profiles", "Include profiles, groups, profile defaults and tab rules", Control::Toggle),
    item(SYNC, "sync.parts.terminal", "Terminal", "Include terminal, input, SSH, search, snippet, notification and log settings", Control::Toggle),
    item(SYNC, "sync.parts.vault", "Vault", "Include only the encrypted vault data", Control::Toggle).details("Turning off a section stops future updates. To remove its data, delete the snapshot and create a new one without that section."),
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

pub const SHORTCUTS: &str = "Keyboard shortcuts";
pub const EXTENSIONS: &str = "Extensions";
pub const PROFILES: &str = "Profiles";
pub const PAGE_IDS: [&str; PAGES.len()] = ["system", "appearance", "profiles", "terminal", "input", "colors", "dock", "shortcuts", "extensions", "search", "ssh", "window", "vault", "sync", "config-file"];
pub const PAGES: [&str; 15] = [SYSTEM, APPEARANCE, PROFILES, TERMINAL, INPUT, COLORS, DOCK, SHORTCUTS, EXTENSIONS, SEARCH, SSH, WINDOW, VAULT, SYNC, CONFIG_FILE];

pub(super) fn shortcut_actions() -> &'static [Action] {
    static ACTIONS: std::sync::OnceLock<Vec<Action>> = std::sync::OnceLock::new();
    ACTIONS.get_or_init(|| Action::all().collect())
}

pub fn shortcut(item: usize) -> Option<Action> {
    shortcut_actions().get(item.checked_sub(SETTINGS.len())?).cloned()
}

pub fn section_of(item: usize) -> &'static str {
    match shortcut(item) {
        Some(_) => SHORTCUTS,
        None => SETTINGS[item].section,
    }
}
