#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum WheelDirection {
    Up,
    Down,
    Left,
    Right,
}

impl WheelDirection {
    pub(crate) fn from_delta(dx: f32, dy: f32) -> Option<Self> {
        if dx.abs() > dy.abs() {
            Some(if dx > 0.0 { Self::Right } else { Self::Left })
        } else if dy != 0.0 {
            Some(if dy > 0.0 { Self::Up } else { Self::Down })
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Mods {
    pub const NONE: Mods = Mods { ctrl: false, shift: false, alt: false, meta: false };

    pub fn any(&self) -> bool {
        self.ctrl || self.shift || self.alt || self.meta
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Escape,
    Backspace,
    Delete,
    Insert,
    Tab,
    Space,
    F(u8),
    Char(char),
    NumPlus,
    NumMinus,
    NumStar,
    NumSlash,
    Apps,
    Control,
    Shift,
    Alt,
    Meta,
    Mouse(MouseButton),
    Gesture(crate::mouse_bindings::Gesture, MouseButton),
    Wheel(WheelDirection),
    ModifiersOnly,
    Other,
}

impl Key {
    pub fn is_modifier(self) -> bool {
        matches!(self, Self::Control | Self::Shift | Self::Alt | Self::Meta)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preedit {
    pub text: String,
    pub cursor: Option<usize>,
}

impl Preedit {
    pub fn new(text: String, cursor: Option<usize>) -> Self {
        let cursor = cursor.filter(|&c| text.is_char_boundary(c));
        Self { text, cursor }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteTarget {
    Bound(u64),
    Primary(u64),
    ProgramClipboard { pane: crate::panes::PaneId, generation: u64, selection: u8, bell: bool },
    Vault(u64),
    ConfigEditor(u64),
    PasteEditor(u64),
    DebugOutput(crate::panes::PaneId),
    DebugFixture,
}

impl PasteTarget {
    pub fn event(self, text: String) -> Event {
        match self {
            Self::ProgramClipboard { pane, generation, selection, bell } => Event::ProgramClipboard { pane, generation, selection, bell, text },
            Self::Bound(request) => Event::ClipboardText { request, text },
            Self::Primary(request) => Event::PrimaryPasted { request, text },
            Self::PasteEditor(request) => Event::PasteEditorText { request, text },
            Self::DebugOutput(pane) => Event::DebugOutputPasted { pane, text },
            Self::DebugFixture => Event::DebugFixturePasted(text),
            Self::Vault(input) => Event::VaultPasted { input, text },
            Self::ConfigEditor(request) => Event::ConfigEditorPasted { request, text },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Resized { width: u32, height: u32 },
    ScaleChanged(f32),
    MouseMove { x: f32, y: f32 },
    MouseDown { x: f32, y: f32, button: MouseButton, clicks: u8 },
    MouseUp { x: f32, y: f32, button: MouseButton },
    Modifiers(Mods),
    Wheel { dx: f32, dy: f32 },
    PreciseWheel { dx: f32, dy: f32, pixels_per_notch: f32 },
    MouseLeave,
    Key { key: Key, mods: Mods, pressed: bool },
    NativeKey { key: Key, mods: Mods, pressed: bool, details: crate::keyboard_protocol::KeyDetails },
    Char(char),
    AltChar(char),
    Pasted(String),
    ClipboardText { request: u64, text: String },
    PrimaryPasted { request: u64, text: String },
    ProgramClipboard { pane: crate::panes::PaneId, generation: u64, selection: u8, bell: bool, text: String },
    VaultPasted { input: u64, text: String },
    ConfigEditorPasted { request: u64, text: String },
    DebugOutputPasted { pane: crate::panes::PaneId, text: String },
    DebugFixturePasted(String),
    PasteEditorText { request: u64, text: String },
    Preedit(Preedit),
    Focus(bool),
    ThemeChanged { dark: bool },
    Animations(bool),
    DroppedFiles(Vec<String>),
    FileDragOver { x: f32, y: f32, count: usize },
    FileDragLeave,
    FilesDropped { x: f32, y: f32, paths: Vec<String> },
    CloseRequested,
    Timer,
    SessionEnding,
    GlobalHotkey,
    NotificationEnded(crate::notifications::Target, crate::notifications::NotificationEnd),
    NotificationClicked(crate::notifications::Target),
    Accessibility(crate::accessibility::Action),
    AccessibilityRefresh,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CursorIcon {
    Hidden,
    Default,
    Text,
    Hand,
    ResizeHorizontal,
    ResizeVertical,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HitArea {
    Client,
    Caption,
    Minimize,
    Maximize,
    Close,
}
